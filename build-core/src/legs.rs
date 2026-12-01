//! The package's own guard rows over the transactions a fixture case
//! stages: what the host's guard assessment checks of a package's
//! `[onchain]` writes, approval spenders and instructions, where no
//! built-in row or chain state is needed. Everything else is the host's
//! (see `host_checks` in the report).
//!
//! Each leg (staged transaction) gets one result:
//! - `pass`: a package row covers it and every check of that row holds;
//! - `fail`: a package row covers it and the host would find against it
//!   (an argument check, native value on a non-payable write, calldata
//!   that does not decode canonically, a signer that is not the wallet);
//! - `host`: nothing here decides it; the notes say what does, when.

use alloy_dyn_abi::{DynSolType, DynSolValue, JsonAbiExt, Specifier};
use alloy_json_abi::{Function, StateMutability};
use alloy_primitives::{Address, U256};
use aomi_spec::guards::package::TokenStandard;
use aomi_spec::guards::svm::SvmAction;
use aomi_spec::guards::{PackageGuards, SupportedAction};
use base64::Engine;
use serde_json::{Value, json};

/// ERC-20 `approve(address,uint256)`.
const APPROVE: [u8; 4] = [0x09, 0x5e, 0xa7, 0xb3];

pub struct Legs<'a> {
    /// The release's guards: `guards.json`, or what `[onchain]` compiles to.
    pub guards: Option<&'a PackageGuards>,
    /// The case's wallets: who `$wallet` is.
    pub evm_wallet: Option<&'a str>,
    pub svm_wallet: Option<&'a str>,
}

/// One leg's findings.
#[derive(Default)]
struct Leg {
    rule: Option<String>,
    fails: Vec<String>,
    host: Vec<String>,
}

impl Leg {
    fn host(note: impl Into<String>) -> Self {
        Self {
            host: vec![note.into()],
            ..Self::default()
        }
    }

    fn json(self, index: usize, stage: &str) -> Value {
        let result = match (self.fails.is_empty(), self.host.is_empty()) {
            (false, _) => "fail",
            (true, false) => "host",
            (true, true) => "pass",
        };
        let mut value = json!({ "tx": index, "stage": stage, "result": result });
        if let Some(rule) = self.rule {
            value["rule"] = rule.into();
        }
        let notes: Vec<String> = self.fails.into_iter().chain(self.host).collect();
        if !notes.is_empty() {
            value["notes"] = notes.into();
        }
        value
    }
}

impl Legs<'_> {
    /// Each staged transaction of a `prepared` outcome, checked.
    pub fn check(&self, prepared: &Value) -> Vec<Value> {
        let txs = prepared["txs"].as_array().map_or(&[][..], Vec::as_slice);
        txs.iter()
            .enumerate()
            .map(|(index, tx)| {
                let stage = tx["stage"].as_str().unwrap_or_default();
                let leg = match (self.guards, stage) {
                    (None, _) => Leg::host(
                        "the package declares no [onchain] rows: Aomi's built-in rows decide when staged",
                    ),
                    (Some(guards), "evm-stage-tx") => self.evm(guards, &tx["args"]),
                    (Some(guards), "svm-stage-ix") => self.svm(guards, &tx["args"]),
                    _ => Leg::host("a whole Solana transaction: decoded and checked when staged"),
                };
                leg.json(index, stage)
            })
            .collect()
    }

    fn evm(&self, guards: &PackageGuards, args: &Value) -> Leg {
        let chain_id = match &args["chain_id"] {
            Value::String(text) => text.parse().ok(),
            value => value.as_u64(),
        };
        let (Some(chain_id), Some(to)) = (chain_id, args["to"].as_str()) else {
            return Leg::host("no chain_id or to: the staging host refuses it");
        };
        let data = match calldata(&args["data"]) {
            Ok(data) => data,
            Err(e) => {
                return Leg::host(format!(
                    "calldata not encoded here ({e}): the host encodes and checks it when staged"
                ));
            }
        };
        let value = amount(&args["value"]);
        let Some(selector) = data.get(..4) else {
            return Leg::host("a native transfer: checked when staged");
        };
        let found = guards.writes.iter().find(|row| {
            row.chain_id == chain_id
                && row.target.eq_ignore_ascii_case(to)
                && hex::decode(&row.selector).is_ok_and(|s| s == selector)
        });
        if let Some(row) = found {
            return self.write(row, &data, value);
        }
        if selector == APPROVE && data.len() >= 68 {
            return spender(guards, chain_id, to, &data);
        }
        Leg::host(format!(
            "no [onchain] write for 0x{} at {to} on chain {chain_id}: Aomi's built-in rows or evaluators decide when staged",
            hex::encode(selector)
        ))
    }

    /// A package write's own checks (the host's `check_rows` and
    /// `check_written` for a row with checks).
    fn write(&self, row: &SupportedAction, data: &[u8], value: Option<U256>) -> Leg {
        let mut leg = Leg {
            rule: Some(row.guard_id.clone()),
            ..Leg::default()
        };
        if let Some(verify) = &row.verify {
            leg.host
                .push(format!("builtin {verify} checks it too, when staged"));
        }
        if data.len() < 4 + row.min_words * 32 {
            leg.fails.push(format!(
                "{}: the calldata is shorter than its arguments",
                row.action
            ));
            return leg;
        }
        let Some(function) = &row.function else {
            return leg;
        };
        match value {
            Some(value)
                if !value.is_zero() && function.state_mutability != StateMutability::Payable =>
            {
                leg.fails.push(format!(
                    "{} sends native value; list it in native_value",
                    row.action
                ))
            }
            Some(_) => {}
            None => leg.fails.push("value is not a number".into()),
        }
        let Ok(values) = function.abi_decode_input(&data[4..]) else {
            leg.fails.push(format!(
                "{}: the calldata does not decode as {}",
                row.action,
                function.signature()
            ));
            return leg;
        };
        // `abi_encode_input` prefixes the selector, as the staged bytes do.
        // TychoRouter calldata ends in an attribution tag the router never
        // reads: the host binds the ABI words before it.
        let encoded = function.abi_encode_input(&values).ok();
        let tycho = row.verify.as_deref() == Some("evm/tycho");
        if !encoded.is_some_and(|abi| abi == data || (tycho && data.starts_with(&abi))) {
            leg.fails.push(format!(
                "{}: the calldata is not canonical ABI bytes",
                row.action
            ));
            return leg;
        }
        for check in row.checks.iter().flatten() {
            self.argument(&mut leg, row, function, &values, check);
        }
        leg
    }

    fn argument(
        &self,
        leg: &mut Leg,
        row: &SupportedAction,
        function: &Function,
        values: &[DynSolValue],
        check: &aomi_spec::guards::ArgCheck,
    ) {
        let parameter = function.inputs.get(check.arg);
        let name = parameter.map_or("", |p| p.name.as_str());
        let expected = match check.expect.as_str() {
            "$wallet" => match self.evm_wallet {
                Some(wallet) => wallet.parse().ok().map(DynSolValue::Address),
                None => {
                    leg.host.push(format!(
                        "{} argument {} {name} must be the wallet: the case has no evm_wallet",
                        row.action, check.arg
                    ));
                    return;
                }
            },
            text => parameter
                .and_then(|p| p.resolve().ok())
                .and_then(|ty| match ty {
                    DynSolType::Array(item) | DynSolType::FixedArray(item, _) => {
                        item.coerce_str(text).ok()
                    }
                    ty => ty.coerce_str(text).ok(),
                }),
        };
        let holds = values.get(check.arg).is_some_and(|value| {
            let items = match value {
                DynSolValue::Array(items) | DynSolValue::FixedArray(items) => items.as_slice(),
                value => std::slice::from_ref(value),
            };
            items.iter().all(|item| Some(item) == expected.as_ref())
        });
        if !holds {
            let want = match check.expect.as_str() {
                "$wallet" => "the wallet",
                text => text,
            };
            leg.fails.push(format!(
                "{} argument {} {name} is not {want}",
                row.action, check.arg
            ));
        }
    }

    fn svm(&self, guards: &PackageGuards, args: &Value) -> Leg {
        let instructions = match &args["instructions"] {
            Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
            value => value.clone(),
        };
        let Some(instructions) = instructions.as_array() else {
            return Leg::host("instructions not read here: checked when staged");
        };
        let rows: Vec<&SvmAction> = guards.instructions.values().flatten().collect();
        let mut leg = Leg::default();
        for (i, ix) in instructions.iter().enumerate() {
            let program = ix["program_id"].as_str().unwrap_or_default();
            let data = ix["data_base64"]
                .as_str()
                .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
                .unwrap_or_default();
            let Some(row) = rows.iter().find(|row| row.matches(program, &data)) else {
                leg.host.push(format!(
                    "instruction {i} ({program}): no [onchain] write; Aomi's built-in rows decide when staged"
                ));
                continue;
            };
            leg.rule.get_or_insert_with(|| row.guard_id.clone());
            let accounts = ix["accounts"].as_array().map_or(&[][..], Vec::as_slice);
            for &at in &row.user_signers {
                let key = accounts.get(at).and_then(|a| a["pubkey"].as_str());
                match (key, self.svm_wallet) {
                    (_, None) => leg.host.push(format!(
                        "instruction {i} {}: account {at} must be the wallet; the case has no svm_wallet",
                        row.action
                    )),
                    (Some(key), Some(wallet)) if key == wallet => {}
                    _ => leg.fails.push(format!(
                        "instruction {i} {}: account {at} is not the wallet",
                        row.action
                    )),
                }
            }
            if !row.user_token_accounts.is_empty() {
                leg.host.push(format!(
                    "instruction {i} {}: the owners of token accounts {:?} are read from chain when staged",
                    row.action, row.user_token_accounts
                ));
            }
            if let Some(verify) = &row.verify {
                leg.host.push(format!(
                    "instruction {i}: builtin {verify} checks it too, when staged"
                ));
            }
        }
        leg
    }
}

/// An `approve` to a spender: covered by a package's `approval_spender`
/// for this token, left to the catalogue for "any known ERC-20".
fn spender(guards: &PackageGuards, chain_id: u64, token: &str, data: &[u8]) -> Leg {
    let spender = Address::from_slice(&data[16..36]);
    let token: Option<Address> = token.parse().ok();
    let rows: Vec<_> = (guards.spenders.iter())
        .filter(|s| s.chain_id == chain_id && s.spender == spender)
        .collect();
    if rows.iter().any(|s| s.token.is_some() && s.token == token) {
        return Leg {
            rule: Some("approval_spender".into()),
            ..Leg::default()
        };
    }
    let any = rows
        .iter()
        .any(|s| s.token.is_none() && s.standard == TokenStandard::Erc20);
    Leg::host(match any {
        true => format!(
            "approval of {spender:#x} for any ERC-20 in Aomi's catalogue: the token is checked when staged"
        ),
        false => format!(
            "no [onchain] approval_spender {spender:#x} for this token: Aomi's built-in rows decide when staged"
        ),
    })
}

/// Wei from a decimal or `0x` string, a number, or nothing (zero).
fn amount(value: &Value) -> Option<U256> {
    match value {
        Value::Null => Some(U256::ZERO),
        Value::Number(n) => n.as_u64().map(U256::from),
        Value::String(text) if text.is_empty() => Some(U256::ZERO),
        Value::String(text) => match text.strip_prefix("0x") {
            Some(hex) => U256::from_str_radix(hex, 16).ok(),
            None => text.parse().ok(),
        },
        _ => None,
    }
}

/// The calldata `evm_stage_tx` stages from its `data` argument, read as
/// the host reads it: `{raw}`, `{signature, args}` (with an empty `raw`
/// beside them), `{encode: {signature, args}}`, or a `0x` string.
fn calldata(data: &Value) -> Result<Vec<u8>, String> {
    let raw =
        |text: &str| hex::decode(text.trim().trim_start_matches("0x")).map_err(|e| e.to_string());
    match data {
        Value::String(text) if text.trim_start().starts_with('{') => {
            calldata(&serde_json::from_str(text).map_err(|e| e.to_string())?)
        }
        Value::String(text) => raw(text),
        Value::Object(object) => {
            let text = |key| {
                object
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
            };
            if object.contains_key("signature") || object.contains_key("args") {
                let args = object
                    .get("args")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice);
                if !text("raw").is_empty() && text("signature").is_empty() && args.is_empty() {
                    return raw(text("raw"));
                }
                return encode(text("signature"), args);
            }
            match object.get("encode").filter(|e| !e.is_null()) {
                Some(encode) => calldata(encode),
                None => raw(text("raw")),
            }
        }
        _ => Err("data is neither an object nor a string".into()),
    }
}

fn encode(signature: &str, args: &[Value]) -> Result<Vec<u8>, String> {
    if signature.is_empty() && args.is_empty() {
        return Ok(Vec::new());
    }
    let function = Function::parse(signature).map_err(|e| e.to_string())?;
    if function.inputs.len() != args.len() {
        return Err(format!(
            "{signature} takes {} arguments",
            function.inputs.len()
        ));
    }
    let values = (function.inputs.iter().zip(args))
        .map(|(param, arg)| {
            let ty = param.resolve().map_err(|e| e.to_string())?;
            ty.coerce_str(&text(arg)).map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, String>>()?;
    // With the selector.
    function
        .abi_encode_input(&values)
        .map_err(|e| e.to_string())
}

/// An argument as the text [`DynSolType::coerce_str`] reads.
fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            format!("[{}]", items.iter().map(text).collect::<Vec<_>>().join(","))
        }
        value => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTER: &str = "0x1111111111111111111111111111111111111111";
    const WALLET: &str = "0x2222222222222222222222222222222222222222";
    const TOKEN: &str = "0x3333333333333333333333333333333333333333";

    fn guards() -> PackageGuards {
        let function = Function::parse("swap(address,uint256)").unwrap();
        let mut payable = Function::parse("deposit(address)").unwrap();
        payable.state_mutability = StateMutability::Payable;
        let row = |function: Function, checks| SupportedAction {
            protocol: "local/demo".into(),
            action: function.name.clone(),
            chain_id: 8453,
            target: ROUTER.into(),
            selector: hex::encode(function.selector()),
            min_words: function.inputs.len(),
            recipient_words: Vec::new(),
            skill_id: "local/demo".into(),
            guard_id: "local/demo/router".into(),
            function: Some(function),
            deployment_code_hash: None,
            checks: Some(checks),
            verify: None,
        };
        let wallet = aomi_spec::guards::ArgCheck {
            arg: 0,
            expect: "$wallet".into(),
        };
        let svm = SvmAction {
            protocol: "local/demo".into(),
            action: "deposit".into(),
            program_id: "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD".into(),
            discriminator: "0102".into(),
            user_signers: vec![0],
            user_token_accounts: Vec::new(),
            counterparties: Vec::new(),
            creates: Vec::new(),
            created_owner: None,
            created_accounts: Vec::new(),
            setup: false,
            guard_id: "local/demo/lend".into(),
            verify: None,
        };
        PackageGuards {
            writes: vec![
                row(function, vec![wallet.clone()]),
                row(payable, vec![wallet]),
            ],
            spenders: vec![aomi_spec::guards::package::Spender {
                chain_id: 8453,
                spender: ROUTER.parse().unwrap(),
                standard: TokenStandard::Erc20,
                token: Some(TOKEN.parse().unwrap()),
            }],
            instructions: [("mainnet-beta".to_owned(), vec![svm])].into(),
            ..PackageGuards::default()
        }
    }

    fn evm(to: &str, data: Value, value: &str) -> Value {
        json!({ "txs": [{ "stage": "evm-stage-tx", "args": {
            "chain_id": 8453, "to": to, "data": data, "value": value,
        } }] })
    }

    fn check(prepared: &Value) -> Value {
        let guards = guards();
        let legs = Legs {
            guards: Some(&guards),
            evm_wallet: Some(WALLET),
            svm_wallet: Some("4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi"),
        };
        legs.check(prepared).remove(0)
    }

    #[test]
    fn a_write_to_the_wallet_passes() {
        let data = json!({ "signature": "swap(address,uint256)", "args": [WALLET, "5"] });
        let leg = check(&evm(ROUTER, data, "0"));
        assert_eq!(leg["result"], "pass", "{leg}");
        assert_eq!(leg["rule"], "local/demo/router");
    }

    #[test]
    fn a_write_to_someone_else_fails() {
        let data = json!({ "signature": "swap(address,uint256)", "args": [TOKEN, "5"] });
        let leg = check(&evm(ROUTER, data, "0"));
        assert_eq!(leg["result"], "fail", "{leg}");
        assert_eq!(leg["notes"][0], "swap argument 0  is not the wallet");
    }

    #[test]
    fn native_value_needs_a_payable_write() {
        let swap = json!({ "signature": "swap(address,uint256)", "args": [WALLET, "5"] });
        let leg = check(&evm(ROUTER, swap, "0x1"));
        assert_eq!(
            leg["notes"][0],
            "swap sends native value; list it in native_value"
        );
        let deposit = json!({ "signature": "deposit(address)", "args": [WALLET] });
        assert_eq!(check(&evm(ROUTER, deposit, "7"))["result"], "pass");
    }

    #[test]
    fn short_or_noncanonical_calldata_fails() {
        let selector = hex::encode(Function::parse("swap(address,uint256)").unwrap().selector());
        let short = json!({ "raw": format!("0x{selector}{}", "00".repeat(32)) });
        assert_eq!(check(&evm(ROUTER, short, "0"))["result"], "fail");
        // A dirty address word decodes nowhere canonically.
        let dirty = json!({ "raw": format!("0x{selector}{}{}", "ff".repeat(32), "00".repeat(32)) });
        assert_eq!(check(&evm(ROUTER, dirty, "0"))["result"], "fail");
    }

    #[test]
    fn approvals_follow_the_declared_spender() {
        let approve = |token| {
            let data = format!("0x095ea7b3{:0>64}{:064x}", &ROUTER[2..], 5);
            check(&evm(token, json!({ "raw": data }), "0"))
        };
        assert_eq!(approve(TOKEN)["result"], "pass");
        assert_eq!(approve(WALLET)["result"], "host");
    }

    #[test]
    fn calls_no_row_declares_are_the_hosts() {
        let leg = check(&evm(TOKEN, json!({ "raw": "0xdeadbeef" }), "0"));
        assert_eq!(leg["result"], "host");
    }

    #[test]
    fn a_solana_signer_must_be_the_wallet() {
        let ix = |signer: &str| {
            let ixs = json!([{
                "program_id": "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD",
                "accounts": [{ "pubkey": signer, "is_signer": true, "is_writable": true }],
                "data_base64": "AQID",
            }]);
            check(&json!({ "txs": [{ "stage": "svm-stage-ix", "args": {
                "instructions": ixs.to_string(),
            } }] }))
        };
        assert_eq!(
            ix("4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi")["result"],
            "pass"
        );
        assert_eq!(
            ix("9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin")["result"],
            "fail"
        );
    }
}
