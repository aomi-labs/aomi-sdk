//! A Solana-only reader for the sandbox tests, built with aomi-sdk's `svm`
//! feature alone: it confirms stake accounts by prefix, discovers one stake
//! account per wallet (as a `claim: api` reader's API would), and reads each
//! account as a staked position of the wallet.

use aomi_sdk::Result;
use aomi_sdk::portfolio::{Account, Contract, Portfolio, Position, ReadCtx, Staked, Wallet};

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

    async fn read(accounts: Vec<Account>, wallet: &Wallet, _: &ReadCtx) -> Result<Vec<Position>> {
        let owner = wallet.svm()?;
        Ok((accounts.into_iter())
            .map(|Account(key)| {
                let position: Position = Staked::new(key)
                    .id(owner)
                    .staked(WSOL, 1_000_000_000u64)
                    .into();
                let evidence = aomi_sdk::serde_json::json!({"stake":1000000000});
                let _ = aomi_sdk::portfolio::publish_evidence(&position, &evidence);
                position
            })
            .collect())
    }
}

aomi_sdk::package!(Stakes);
