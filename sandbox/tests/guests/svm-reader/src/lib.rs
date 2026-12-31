//! A Solana-only reader for the sandbox tests, built with aomi-sdk's `svm`
//! feature alone: it confirms stake accounts by prefix, discovers one stake
//! account per wallet (as a `claim: api` reader's API would), and reads each
//! account as a staked position of the wallet. An account named `Perp<size>`
//! is a perp of that size. Asked for a share's worth, it says only that.

use aomi_sdk::Result;
use aomi_sdk::portfolio::venue::{Holding, Instrument, Side};
use aomi_sdk::portfolio::{
    Account, Contract, Depth, Fact, Perp, Portfolio, Position, ReadCtx, Staked, Wallet, state,
};

const WSOL: &str = "So11111111111111111111111111111111111111112";

pub struct Stakes;

impl Portfolio for Stakes {
    const NAME: &'static str = "stakes";
    type Item = Account;

    async fn confirm(contract: Contract, _: &ReadCtx) -> Result<bool> {
        Ok(contract.as_str().starts_with("Stake"))
    }

    async fn discover(wallet: &Wallet, _: &ReadCtx) -> Result<Vec<Account>> {
        Ok(vec![Account(format!("Stake{}", &wallet.svm()?[..8]))])
    }

    async fn read(accounts: Vec<Account>, wallet: &Wallet, ctx: &ReadCtx) -> Result<Vec<Position>> {
        let owner = wallet.svm()?;
        if ctx.depth() == Depth::Share {
            for Account(key) in accounts {
                let worth = key.strip_prefix("Stake").unwrap_or("not a number");
                state(key.as_str(), None, Fact::Share(worth.into()))?;
            }
            return Ok(Vec::new());
        }
        (accounts.into_iter())
            .map(|Account(key)| {
                let Some(size) = key.strip_prefix("Perp").map(str::to_owned) else {
                    let stake = Staked::new(key).id(owner);
                    let stake = stake.staked(WSOL, 1_000_000_000u64);
                    return Ok(stake.fact(Fact::Asked(1_766_000_000))?.into());
                };
                Perp::new(key).id(owner).holding(Holding {
                    instrument: Instrument {
                        venue: "venue".into(),
                        symbol: "SOL".into(),
                        settlement: "USD".into(),
                    },
                    account: owner.into(),
                    side: Side::Short,
                    size,
                    entry: Some("150.5".into()),
                    mark: None,
                    unrealized_pnl: None,
                    liquidation: None,
                    leverage: None,
                    margin: None,
                })
            })
            .collect()
    }
}

aomi_sdk::package!(Stakes);
