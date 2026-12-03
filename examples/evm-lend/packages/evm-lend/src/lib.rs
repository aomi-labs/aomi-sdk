//! evm-lend: one read tool over the `[onchain.pool]` entry of aomi.toml.
//! Staging `supply` and `withdraw` needs no code: the skill tells the
//! model to stage them, and the host checks them against `[onchain]`.

use aomi_sdk::alloy::primitives::{Address, U256, hex};
use aomi_sdk::alloy::sol_types::SolCall;
use aomi_sdk::{Ctx, Family, Outcome, Result, Tool, chain, err};
use serde_json::json;

// One module per `[onchain.<label>]`: `pool::ADDRESS` and the call types of
// its ABI, from the `generated/descriptor.json` that `aomi build gen` writes.
aomi_sdk::onchain!();

/// Base's EVM chain id: `chain::evm` takes the number.
const BASE: u64 = 8453;

// `#[aomi(..)]` types a field for titles and chips (`x-aomi` in the schema).
#[aomi_sdk::fields]
#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct PositionArgs {
    /// The wallet to read. The connected EVM wallet when omitted.
    #[aomi(wallet)]
    wallet: Option<String>,
}

pub struct Position;

impl Tool for Position {
    const NAME: &'static str = "position";
    const DESCRIPTION: &'static str =
        "A wallet's Aave V3 position on Base: collateral, debt, borrowing room and health factor.";
    type Args = PositionArgs;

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
            .ok_or_else(|| err("not_deployed", "aomi.toml has no base address for pool"))?;

        let data = pool::getUserAccountDataCall { user }.abi_encode();
        let reply = chain::evm(BASE)
            .call(json!({ "to": pool, "data": hex::encode_prefixed(&data) }))
            .await?;
        let bytes = hex::decode(reply.as_str().unwrap_or_default())
            .map_err(|e| err("bad_reply", e.to_string()))?;
        let account = pool::getUserAccountDataCall::abi_decode_returns(&bytes)
            .map_err(|e| err("bad_reply", e.to_string()))?;

        Ok(Outcome::data(json!({
            "wallet": format!("{user:#x}"),
            "collateral_usd": usd(account.totalCollateralBase),
            "debt_usd": usd(account.totalDebtBase),
            "available_borrows_usd": usd(account.availableBorrowsBase),
            "ltv_bps": account.ltv.saturating_to::<u64>(),
            "liquidation_threshold_bps": account.currentLiquidationThreshold.saturating_to::<u64>(),
            "health_factor": health(account.healthFactor, account.totalDebtBase),
        })))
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

aomi_sdk::package!(Position);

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
