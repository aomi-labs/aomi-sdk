//! aomi/uniswap, part v2: Uniswap V2 pairs. The claim rule is `parent:
//! factory` with no `confirm` function, because `getPair` takes the two
//! tokens, not the pair: this reader's `confirm` asks the pair for its tokens
//! and the factory (at a fixed address) for the pair of those tokens.

use aomi_sdk::Result;
use aomi_sdk::alloy::primitives::{Address, U256};
use aomi_sdk::portfolio::{Contract, PoolShare, Portfolio, Position, ReadCtx, Wallet};

pub struct Pairs;

impl Portfolio for Pairs {
    const NAME: &'static str = "v2_pairs";
    type Item = Address;

    async fn confirm(contract: Contract, ctx: &ReadCtx) -> Result<bool> {
        let addr = contract.evm()?;
        let mut batch = ctx.batch();
        let t0 = batch.add(addr, &pair::token0Call {});
        let t1 = batch.add(addr, &pair::token1Call {});
        let replies = batch.run().await?;
        // Not a pair at all (no token0/token1): not ours.
        let (Ok(t0), Ok(t1)) = (replies.get(t0), replies.get(t1)) else {
            return Ok(false);
        };
        let factory = ctx.deployed(factory::ADDRESS)?;
        let known = ctx
            .call(
                factory,
                &factory::getPairCall {
                    tokenA: t0,
                    tokenB: t1,
                },
            )
            .await?;
        Ok(known == addr)
    }

    async fn read(pairs: Vec<Address>, wallet: &Wallet, ctx: &ReadCtx) -> Result<Vec<Position>> {
        let owner = wallet.evm()?;
        let mut batch = ctx.batch();
        let slots: Vec<_> = (pairs.iter())
            .map(|p| {
                (
                    batch.add(*p, &pair::balanceOfCall { owner }),
                    batch.add(*p, &pair::totalSupplyCall {}),
                    batch.add(*p, &pair::getReservesCall {}),
                    batch.add(*p, &pair::token0Call {}),
                    batch.add(*p, &pair::token1Call {}),
                )
            })
            .collect();
        let r = batch.run().await?;
        let mut out = Vec::with_capacity(pairs.len());
        for (p, (balance, supply, reserves, t0, t1)) in pairs.into_iter().zip(slots) {
            let reserves = r.get(reserves)?;
            out.push(
                PoolShare::new(p)
                    .balance(r.get(balance)?)
                    .supply(r.get(supply)?)
                    .reserve(r.get(t0)?, U256::from(reserves.reserve0))
                    .reserve(r.get(t1)?, U256::from(reserves.reserve1))
                    .into(),
            );
        }
        Ok(out)
    }
}

aomi_sdk::package!(Pairs);
