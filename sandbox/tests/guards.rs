//! Guards on their own engine: what a package's guard answers, and that it
//! can reach nothing but the call it is given. The guest is
//! `tests/guests/guards`.

use aomi_sandbox::guard::{Call, EvmCall, GuardModule, Guards, Operation, Quote, Severity};
use aomi_sandbox::{Error, ErrorCode};

const GUARDS: &[u8] = include_bytes!("fixtures/guards.wasm");
const WALLET: &str = "0x1111111111111111111111111111111111111111";
const OTHER: &str = "0x2222222222222222222222222222222222222222";

fn load(wasm: &[u8]) -> Result<GuardModule, Error> {
    Guards::new(None).unwrap().load(wasm)
}

/// `swap(to, 5)` from the wallet, quoted at `quoted`.
fn swap(to: &str, quoted: Option<&str>) -> Call {
    let mut data = vec![0xd0, 0x04, 0xf0, 0xf7];
    data.extend([0; 12]);
    data.extend(
        (2..42)
            .step_by(2)
            .map(|i| u8::from_str_radix(&to[i..i + 2], 16).unwrap()),
    );
    data.extend([0; 31]);
    data.push(5);
    Call {
        operation: Operation::Evm(EvmCall {
            chain_id: 1,
            to: OTHER.into(),
            value: "0".into(),
            data,
        }),
        wallet: WALLET.into(),
        wallets: vec![WALLET.into()],
        quote: quoted.map(|amount| Quote {
            host: "api.test".into(),
            body: format!(r#"{{"amount":"{amount}"}}"#),
            transactions: vec![],
        }),
        now: 1,
    }
}

#[test]
fn a_guard_answers_from_the_call_and_its_quote() {
    let module = load(GUARDS).unwrap();
    assert!(module.names().contains(&"recipient".to_owned()));
    let good = module.check("recipient", &swap(WALLET, Some("5"))).unwrap();
    assert!(good.findings.is_empty() && good.gaps.is_empty(), "{good:?}");
    assert_eq!(good.says.as_deref(), Some("Paid to your wallet"));

    let bad = module.check("recipient", &swap(OTHER, Some("6"))).unwrap();
    let blocks = bad
        .findings
        .iter()
        .filter(|f| f.severity == Severity::Block);
    assert_eq!(blocks.count(), 2, "{bad:?}");
    assert!(bad.findings[0].message.contains(OTHER), "{bad:?}");

    let unquoted = module.check("recipient", &swap(WALLET, None)).unwrap();
    assert_eq!(unquoted.gaps, ["The quote was not recorded"]);
}

#[test]
fn a_guard_reaches_nothing_and_stays_within_its_limits() {
    let module = load(GUARDS).unwrap();
    let call = swap(WALLET, None);
    for (guard, code) in [
        ("clock", ErrorCode::PackageTrap),
        ("spin", ErrorCode::PackageTimeout),
        ("grow", ErrorCode::PackageTrap),
        ("chatty", ErrorCode::ResultTooLarge),
        ("lost", ErrorCode::PackageTrap),
        ("nothing", ErrorCode::PackageTrap),
    ] {
        let error = module.check(guard, &call).expect_err(guard);
        assert_eq!(error.code, code, "{guard}: {}", error.message);
    }
}

#[test]
fn the_same_call_gives_the_same_report() {
    let call = swap(WALLET, None);
    let order = || load(GUARDS).unwrap().check("order", &call).unwrap();
    assert_eq!(order(), order());
}

#[test]
fn a_component_without_guards_is_refused() {
    let error = load(include_bytes!("fixtures/venue_reader.wasm"))
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::ContractMismatch);
}
