//! A tool and a position reader in one flat `package!` list, called through
//! the WIT guest natively: `describe` lists each in its own list, and the
//! reader door reads through a native chain.
#![cfg(feature = "evm")]

use std::rc::Rc;

use aomi_sdk::alloy::primitives::{Address, U256, address, hex};
use aomi_sdk::alloy::sol_types::{SolCall, sol};
use aomi_sdk::bindings::Guest;
use aomi_sdk::bindings::exports::aomi::package::reader::Guest as Reader;
use aomi_sdk::portfolio::{
    Item, LegRole, Portfolio, Position, PositionKind, ReadCtx, Vault, Wallet,
};
use aomi_sdk::testing::{ChainHost, HostError, ReadReply, with_chain_host};
use aomi_sdk::{Chain, Ctx, Outcome, Result, Tool};

sol! {
    function balanceOf(address account) returns (uint256);
}

pub struct Ping;
impl Tool for Ping {
    const NAME: &'static str = "ping";
    const DESCRIPTION: &'static str = "Ping.";
    const WRITES: Option<bool> = Some(false);
    const ICON: Option<&'static str> = Some("icon.svg");
    type Args = serde_json::Value;
    fn output_schema() -> serde_json::Value {
        aomi_sdk::output_schema::<String>()
    }
    async fn run(_: Self::Args, _: &Ctx) -> Result<Outcome> {
        Ok(Outcome::data(serde_json::json!("pong")))
    }
}

pub struct Shares;
impl Portfolio for Shares {
    const NAME: &'static str = "shares";
    const PART: Option<&'static str> = Some("v1");
    type Item = Address;
    async fn read(vaults: Vec<Address>, wallet: &Wallet, ctx: &ReadCtx) -> Result<Vec<Position>> {
        let account = wallet.evm()?;
        let mut batch = ctx.batch();
        let slots: Vec<_> = (vaults.iter())
            .map(|v| batch.add(*v, &balanceOfCall { account }))
            .collect();
        let r = batch.run().await?;
        let mut out = Vec::new();
        for (v, s) in vaults.into_iter().zip(slots) {
            out.push(Vault::new(v).shares(r.get(s)?).into());
        }
        Ok(out)
    }
}

aomi_sdk::package!(Ping, Shares);

const VAULT: Address = address!("0x00000000000000000000000000000000000000aa");
const WALLET: &str = "0x00000000000000000000000000000000000000bb";

/// Answers the one `eth_call` of a batch of one: balanceOf = 7, at block 9.
struct OneCall;
impl ChainHost for OneCall {
    fn evm_read(
        &self,
        chain_id: u64,
        view: &aomi_sdk::chain::View,
        method: &str,
        params: &str,
    ) -> std::result::Result<ReadReply, HostError> {
        assert_eq!((chain_id, method), (8453, "eth_call"));
        assert!(matches!(view, aomi_sdk::chain::View::Block(9)));
        let params: serde_json::Value = serde_json::from_str(params).unwrap();
        let data = balanceOfCall {
            account: WALLET.parse().unwrap(),
        }
        .abi_encode();
        assert_eq!(params[0]["data"], hex::encode_prefixed(data));
        let seven = format!("0x{:064x}", 7);
        Ok(ReadReply {
            result: serde_json::json!(seven).to_string(),
            at: Some(9),
        })
    }
}

#[test]
fn describe_lists_tools_and_readers_apart() {
    let manifest = AomiPackage::describe();
    assert_eq!(manifest.tools.len(), 1);
    assert_eq!(manifest.tools[0].writes, Some(false));
    assert_eq!(manifest.tools[0].icon.as_deref(), Some("icon.svg"));
    assert_eq!(manifest.readers.len(), 1);
    assert_eq!(manifest.readers[0].name, "shares");
    assert_eq!(manifest.readers[0].part.as_deref(), Some("v1"));
}

#[test]
fn the_reader_door_reads_at_the_block() {
    let ctx = aomi_sdk::bindings::aomi::package::types::ReadContext {
        chain: Chain::Evm(8453),
        block: Some(9),
    };
    let positions = with_chain_host(Rc::new(OneCall), || {
        <AomiPackage as Reader>::read(
            "shares".into(),
            vec![Item::Contract(format!("{VAULT:#x}"))],
            WALLET.into(),
            ctx.clone(),
        )
    })
    .unwrap();
    assert_eq!(positions.len(), 1);
    assert_eq!(positions[0].kind, PositionKind::Vault);
    assert_eq!(positions[0].legs[0].role, LegRole::Held);
    assert_eq!(positions[0].legs[0].amount, U256::from(7).to_string());
    // An item of another shape fails the call, naming the shape.
    let e = <AomiPackage as Reader>::read(
        "shares".into(),
        vec![Item::Account("x".into())],
        WALLET.into(),
        ctx.clone(),
    )
    .unwrap_err();
    assert_eq!(e.code, "invalid_items");
    let e = <AomiPackage as Reader>::confirm("nope".into(), WALLET.into(), ctx).unwrap_err();
    assert_eq!(e.code, "unknown_reader");
}
