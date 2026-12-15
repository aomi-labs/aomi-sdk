//! aomi/erc4626 ("Vault"): the generic ERC-4626 reader. Another package's
//! claim rule finds the vaults (Morpho's factory, Yearn's registry); this
//! reader turns each claimed vault into shares and what they redeem for.

use aomi_sdk::alloy::primitives::{Address, U256};
use aomi_sdk::portfolio::{Portfolio, Position, ReadCtx, Vault, Wallet};
use aomi_sdk::{Result, err};

pub struct Vaults;

impl Portfolio for Vaults {
    const NAME: &'static str = "vaults";
    type Item = Address;

    async fn read(vaults: Vec<Address>, wallet: &Wallet, ctx: &ReadCtx) -> Result<Vec<Position>> {
        let account = wallet.evm()?;
        // Round 1: shares and the asset of every vault.
        let mut batch = ctx.batch();
        let first: Vec<_> = (vaults.iter())
            .map(|v| {
                let shares = batch.add(*v, &vault::balanceOfCall { account });
                let asset = batch.add(*v, &vault::assetCall {});
                (shares, asset)
            })
            .collect();
        let replies = batch.run().await?;
        let mut held = Vec::with_capacity(vaults.len());
        for (v, (shares, asset)) in vaults.iter().zip(first) {
            held.push((*v, replies.get(shares)?, replies.get(asset)?));
        }
        // Round 2: what the shares redeem for.
        let mut batch = ctx.batch();
        let assets: Vec<_> = (held.iter())
            .map(|(v, shares, _)| batch.add(*v, &vault::convertToAssetsCall { shares: *shares }))
            .collect();
        let replies = batch.run().await?;
        let mut out = Vec::with_capacity(held.len());
        for ((v, shares, asset), slot) in held.into_iter().zip(assets) {
            let amount: U256 = replies
                .get(slot)
                .map_err(|e| err("vault_read", format!("{v}: {}", e.message)))?;
            out.push(Vault::new(v).shares(shares).assets(asset, amount).into());
        }
        Ok(out)
    }
}

aomi_sdk::package!(Vaults);
