//! `contracts!()` turns the descriptor `aomi build gen` writes into call
//! types: the selector and addresses are the descriptor's.
#![cfg(feature = "evm")]

use aomi_sdk::alloy::primitives::{Address, U256, address};
use aomi_sdk::alloy::sol_types::SolCall;
use serde_json::Value;

aomi_sdk::contracts!("tests/fixtures/aave");

fn descriptor() -> Value {
    let text = include_str!("fixtures/aave/generated/descriptor.json");
    serde_json::from_str(text).unwrap()
}

#[test]
fn contracts_macro_encodes_described_call() {
    let wallet = address!("00000000000000000000000000000000000000aa");
    let usdc = address!("a0b86991c6218b36c1d19d4a2e9eb0ce3606eb48");
    let call = pool::supplyCall {
        asset: usdc,
        amount: U256::from(100_000_000u64),
        onBehalfOf: wallet,
        referralCode: 0,
    };
    let data = call.abi_encode();
    let pool = &descriptor()["contracts"]["pool"];
    let supply = pool["writes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "supply")
        .unwrap();
    assert_eq!(format!("0x{}", hex(&data[..4])), supply["selector"]);
    assert_eq!(pool::supplyCall::SIGNATURE, supply["signature"]);
    assert_eq!(data.len(), 4 + 4 * 32);
    assert_eq!(&data[4 + 12..4 + 32], usdc.as_slice());

    // An unnamed argument is positional; reads are typed too.
    let deposit = gateway::depositETHCall {
        _0: Address::ZERO,
        onBehalfOf: wallet,
        referralCode: 0,
    };
    assert_eq!(hex(&deposit.abi_encode()[..4]), "474cf53d");
    let _ = gateway::getWETHAddressCall {};

    let deployed: Vec<(&str, &str)> = pool["address"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(chain, address)| (chain.as_str(), address.as_str().unwrap()))
        .collect();
    assert_eq!(pool::ADDRESS, deployed.as_slice());
}

/// The build carries the sha256 of the descriptor it compiled from, which
/// the publish check compares with the release's own.
#[test]
fn contracts_macro_marks_its_descriptor() {
    use sha2::Digest;
    let descriptor = include_bytes!("fixtures/aave/generated/descriptor.json");
    let mark = format!(
        "aomi-descriptor-sha256:{}",
        hex(&sha2::Sha256::digest(descriptor))
    );
    let binary = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    assert!(binary.windows(mark.len()).any(|w| w == mark.as_bytes()));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
