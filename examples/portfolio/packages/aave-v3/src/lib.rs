//! aomi/aave, part v3: one Lending position per wallet and market. An item
//! is a market's pool (Core, Prime, ... each has its own); the reader finds
//! the market's data provider from the pool and reads, per reserve, the
//! wallet's aToken balance and its variable and stable debt.

use aomi_sdk::Result;
use aomi_sdk::alloy::primitives::Address;
use aomi_sdk::portfolio::{Lending, Portfolio, Position, ReadCtx, Wallet};

pub struct Accounts;

impl Portfolio for Accounts {
    const NAME: &'static str = "v3_accounts";
    type Item = Address;

    async fn discover(_: &Wallet, ctx: &ReadCtx) -> Result<Vec<Address>> {
        Ok([pool::ADDRESS, prime_pool::ADDRESS]
            .into_iter()
            .filter_map(|market| ctx.deployed(market).ok())
            .collect())
    }

    async fn read(pools: Vec<Address>, wallet: &Wallet, ctx: &ReadCtx) -> Result<Vec<Position>> {
        let user = wallet.evm()?;
        // Round 1: each market's addresses provider and reserves.
        let mut batch = ctx.batch();
        let first: Vec<_> = (pools.iter())
            .map(|p| {
                let provider = batch.add(*p, &pool::ADDRESSES_PROVIDERCall {});
                let reserves = batch.add(*p, &pool::getReservesListCall {});
                (provider, reserves)
            })
            .collect();
        let r = batch.run().await?;
        let mut markets = Vec::with_capacity(pools.len());
        for (p, (provider, reserves)) in pools.iter().zip(first) {
            markets.push((*p, r.get(provider)?, r.get(reserves)?));
        }
        // Round 2: each market's data provider.
        let mut batch = ctx.batch();
        let slots: Vec<_> = (markets.iter())
            .map(|(_, provider, _)| {
                batch.add(*provider, &addresses_provider::getPoolDataProviderCall {})
            })
            .collect();
        let r = batch.run().await?;
        let data: Vec<Address> = slots.into_iter().map(|s| r.get(s)).collect::<Result<_>>()?;
        // Round 3: the wallet's balances in every reserve of every market.
        let mut batch = ctx.batch();
        let slots: Vec<Vec<_>> = (markets.iter().zip(&data))
            .map(|((_, _, reserves), provider)| {
                (reserves.iter())
                    .map(|asset| {
                        let call = data_provider::getUserReserveDataCall {
                            asset: *asset,
                            user,
                        };
                        (*asset, batch.add(*provider, &call))
                    })
                    .collect()
            })
            .collect();
        let r = batch.run().await?;
        let mut out = Vec::new();
        for ((pool, _, _), reserves) in markets.iter().zip(slots) {
            let mut account = Lending::new(*pool);
            for (asset, slot) in reserves {
                let d = r.get(slot)?;
                if !d.currentATokenBalance.is_zero() {
                    account = account.supplied(asset, d.currentATokenBalance);
                }
                let debt = d.currentVariableDebt + d.currentStableDebt;
                if !debt.is_zero() {
                    account = account.borrowed(asset, debt);
                }
            }
            if !account.is_empty() {
                out.push(account.into());
            }
        }
        Ok(out)
    }
}

aomi_sdk::package!(Accounts);
