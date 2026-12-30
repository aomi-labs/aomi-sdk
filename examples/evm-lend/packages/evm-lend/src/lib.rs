//! evm-lend: a `position` tool and a portfolio reader over the contracts in
//! `aomi.yaml`. Staging `supply` and `withdraw` needs no code: the skill tells
//! the model to stage them, and the host checks them against `calls`.

use aomi_sdk::alloy::primitives::{Address, U256, hex};
use aomi_sdk::alloy::sol_types::SolCall;
use aomi_sdk::portfolio::{self, Lending, Portfolio, ReadCtx, Wallet};
use aomi_sdk::{Ctx, Family, Outcome, Result, Tool, chain, err, output_schema};
use serde_json::json;

// `package!` below makes one module per contract, with its `ADDRESS` and the
// call types of its ABI, from the `generated/descriptor.json` that
// `aomi build gen` writes.

/// Base's EVM chain id: `chain::evm` takes the number.
const BASE: u64 = 8453;

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct PositionArgs {
    /// The wallet to read. The connected EVM wallet when omitted.
    wallet: Option<String>,
}

/// What the tool returns. Its doc comments are the output schema's descriptions.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct AccountSummary {
    wallet: String,
    collateral_usd: String,
    debt_usd: String,
    available_borrows_usd: String,
    ltv_bps: u64,
    liquidation_threshold_bps: u64,
    /// Below 1 the position can be liquidated; `none` with no debt.
    health_factor: String,
}

pub struct Position;

impl Tool for Position {
    const NAME: &'static str = "position";
    const DESCRIPTION: &'static str =
        "A wallet's Aave V3 position on Base: collateral, debt, borrowing room and health factor.";
    type Args = PositionArgs;

    fn output_schema() -> serde_json::Value {
        output_schema::<AccountSummary>()
    }

    async fn run(args: PositionArgs, ctx: &Ctx) -> Result<Outcome> {
        let wallet = match args.wallet {
            Some(wallet) => wallet,
            None => ctx
                .wallet(Family::Evm)
                .map(|w| w.address.clone())
                .ok_or_else(|| err("no_wallet", "connect an EVM wallet or name one"))?,
        };
        let user: Address = wallet
            .parse()
            .map_err(|_| err("invalid_args", format!("{wallet} is not an EVM address")))?;
        let pool = pool::ADDRESS
            .iter()
            .find(|(chain, _)| *chain == "base")
            .map(|(_, address)| *address)
            .ok_or_else(|| err("not_deployed", "aomi.yaml has no base address for pool"))?;

        let data = pool::getUserAccountDataCall { user }.abi_encode();
        let reply = chain::evm(BASE)
            .call(json!({ "to": pool, "data": hex::encode_prefixed(&data) }))
            .await?;
        let bytes = hex::decode(reply.as_str().unwrap_or_default())
            .map_err(|e| err("bad_reply", e.to_string()))?;
        let account = pool::getUserAccountDataCall::abi_decode_returns(&bytes)
            .map_err(|e| err("bad_reply", e.to_string()))?;

        Ok(Outcome::data(AccountSummary {
            wallet: format!("{user:#x}"),
            collateral_usd: usd(account.totalCollateralBase),
            debt_usd: usd(account.totalDebtBase),
            available_borrows_usd: usd(account.availableBorrowsBase),
            ltv_bps: account.ltv.saturating_to::<u64>(),
            liquidation_threshold_bps: account.currentLiquidationThreshold.saturating_to::<u64>(),
            health_factor: health(account.healthFactor, account.totalDebtBase),
        }))
    }
}

/// Aave's base currency is US dollars with 8 decimals; two are kept.
fn usd(value: U256) -> String {
    let cents = (value / U256::from(1_000_000u64)).saturating_to::<u128>();
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// The health factor has 18 decimals; with no debt it is `none`.
fn health(factor: U256, debt: U256) -> String {
    if debt.is_zero() {
        return "none".into();
    }
    let hundredths = (factor / U256::from(10u64).pow(U256::from(16u64))).saturating_to::<u128>();
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

/// What the wallet supplied and borrowed, for the portfolio page.
pub struct Account;

impl Portfolio for Account {
    const NAME: &'static str = "account";
    type Item = Address;

    async fn discover(_: &Wallet, ctx: &ReadCtx) -> Result<Vec<Address>> {
        Ok(vec![ctx.deployed(pool::ADDRESS)?])
    }

    async fn read(
        pools: Vec<Address>,
        wallet: &Wallet,
        ctx: &ReadCtx,
    ) -> Result<Vec<portfolio::Position>> {
        let user = wallet.evm()?;
        let provider = ctx.deployed(data_provider::ADDRESS)?;
        let mut positions = Vec::new();
        for pool in pools {
            let mut batch = ctx.batch();
            let reserves = batch.add(pool, &pool::getReservesListCall {});
            let reserves = batch.run().await?.get(reserves)?;

            // One batch counts as one read, however many reserves it asks for.
            let mut batch = ctx.batch();
            let slots: Vec<_> = reserves
                .into_iter()
                .map(|asset| {
                    let call = data_provider::getUserReserveDataCall { asset, user };
                    (asset, batch.add(provider, &call))
                })
                .collect();
            let replies = batch.run().await?;

            let mut account = Lending::new(pool);
            for (asset, slot) in slots {
                let reserve = replies.get(slot)?;
                if !reserve.currentATokenBalance.is_zero() {
                    account = account.supplied(asset, reserve.currentATokenBalance);
                }
                let debt = reserve.currentVariableDebt + reserve.currentStableDebt;
                if !debt.is_zero() {
                    account = account.borrowed(asset, debt);
                }
            }
            if !account.is_empty() {
                positions.push(account.into());
            }
        }
        Ok(positions)
    }
}

aomi_sdk::package!(Position, Account);

#[cfg(test)]
mod tests {
    // Each fixture runs here natively and, compiled, in the real sandbox
    // through `aomi build test`.
    #[test]
    fn fixtures() {
        aomi_sdk::testing::run_fixtures!("fixtures");
    }

    #[test]
    fn usd_keeps_two_decimals() {
        assert_eq!(
            super::usd(aomi_sdk::alloy::primitives::U256::from(123_456_789u64)),
            "1.23"
        );
    }
}
