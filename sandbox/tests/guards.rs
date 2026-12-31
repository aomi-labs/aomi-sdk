//! Guards on their own engine: what a package's guard answers, and that it
//! can reach nothing but the call it is given. The same for calls that carry
//! other calls, which the package opens and seals. The guest is
//! `tests/guests/guards`.

use aomi_sandbox::guard::{Call, EvmCall, GuardModule, Guards, Operation, Quote, Severity};
use aomi_sandbox::{Error, ErrorCode};

const GUARDS: &[u8] = include_bytes!("fixtures/guards.wasm");
/// The same guards built for contract 2.6, which has no `wrap`.
const GUARDS_2_6: &[u8] = include_bytes!("fixtures/guards-2.6.wasm");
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

/// `run(context, [(OTHER, 1, 0x01), (WALLET, 0, 0x02)])`, encoded by hand.
fn batch(context: &[u8]) -> EvmCall {
    let word = |n: usize| {
        let mut word = [0u8; 32];
        word[24..].copy_from_slice(&(n as u64).to_be_bytes());
        word
    };
    let bytes = |bytes: &[u8]| {
        let mut out = word(bytes.len()).to_vec();
        out.extend(bytes);
        out.resize(32 + bytes.len().next_multiple_of(32), 0);
        out
    };
    let step = |to: u8, value: usize, data: u8| {
        let mut out = vec![0; 12];
        out.extend([to; 20]);
        out.extend(word(value));
        out.extend(word(96));
        out.extend(bytes(&[data]));
        out
    };
    let (first, second) = (step(0x22, 1, 1), step(0x11, 0, 2));
    let mut steps = word(2).to_vec();
    steps.extend(word(64));
    steps.extend(word(64 + first.len()));
    steps.extend(first);
    steps.extend(second);
    let context = bytes(context);
    let mut data = vec![0x3e, 0x2d, 0x29, 0xe0];
    data.extend(word(64));
    data.extend(word(64 + context.len()));
    data.extend(context);
    data.extend(steps);
    EvmCall {
        chain_id: 1,
        to: OTHER.into(),
        value: "0".into(),
        data,
    }
}

#[test]
fn a_call_opens_to_its_steps_and_takes_a_permission() {
    let module = load(GUARDS).unwrap();
    assert_eq!(
        module.wraps(),
        ["run_together", "run_swapped", "run_endless", "run_empty"]
    );
    let call = batch(&[]);
    let opened = module.open("run_together", &call, WALLET).unwrap();
    let steps: Vec<_> = (opened.steps.iter())
        .map(|step| (&*step.to, &*step.value, &*step.data))
        .collect();
    assert_eq!(steps, [(OTHER, "1", &[1][..]), (WALLET, "0", &[2])]);
    assert!(opened.delegate.is_some());

    let seal = |call: &EvmCall, context: &[u8]| {
        let sealed = module.seal("run_together", call, WALLET, context);
        sealed.unwrap()
    };
    let once = seal(&call, &[7; 40]);
    assert_eq!(once, batch(&[7; 40]));
    // A second permission takes the first one's place.
    assert_eq!(seal(&once, &[8; 33]), batch(&[8; 33]));
    assert_eq!(seal(&once, &[]), call);
}

#[test]
fn a_call_that_is_not_read_completely_or_opens_to_nothing_is_refused() {
    let module = load(GUARDS).unwrap();
    let mut longer = batch(&[]);
    longer.data.push(0);
    let mut shorter = batch(&[]);
    shorter.data.pop();
    for (tool, call, code) in [
        ("run_together", &longer, ErrorCode::PackageTrap),
        ("run_together", &shorter, ErrorCode::PackageTrap),
        ("run_endless", &batch(&[]), ErrorCode::ResultTooLarge),
        ("run_empty", &batch(&[]), ErrorCode::PackageTrap),
        ("another_tool", &batch(&[]), ErrorCode::PackageTrap),
    ] {
        let error = module.open(tool, call, WALLET).expect_err(tool);
        assert_eq!(error.code, code, "{tool}: {}", error.message);
    }
}

#[test]
fn sealing_may_change_nothing_but_the_permission() {
    let module = load(GUARDS).unwrap();
    let seal = |tool| {
        let sealed = module.seal(tool, &batch(&[]), WALLET, &[7]);
        sealed.expect_err(tool).message
    };
    assert_eq!(
        seal("run_swapped"),
        "sealing changed more than the permission"
    );
    assert!(seal("run_endless").starts_with("no_permission"));
}

#[test]
fn guards_of_contract_2_6_still_run_and_open_nothing() {
    let module = load(GUARDS_2_6).unwrap();
    let report = module.check("recipient", &swap(WALLET, None)).unwrap();
    assert_eq!(report.says.as_deref(), Some("Paid to your wallet"));
    assert!(module.wraps().is_empty());
    let error = module.open("run_together", &batch(&[]), WALLET);
    assert_eq!(error.unwrap_err().code, ErrorCode::ContractMismatch);
}
