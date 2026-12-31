//! The package's own guard rows over the transactions a fixture case
//! stages: what the host's guard assessment checks of a package's
//! `[contracts]` writes, approval spenders and instructions, and by the
//! package's own Rust guards, where no built-in row or chain state is
//! needed. Everything else is the host's
//! (see `host_checks` in the report).
//!
//! Each leg (staged transaction) gets one result:
//! - `pass`: a package row covers it and every check of that row holds;
//! - `fail`: a package row covers it and the host would find against it
//!   (an argument check, native value on a non-payable write, calldata
//!   that does not decode canonically, a signer that is not the wallet);
//! - `host`: nothing here decides it; the notes say what does, when.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use alloy_dyn_abi::{DynSolValue, JsonAbiExt, Specifier};
use alloy_json_abi::{Function, StateMutability};
use alloy_primitives::{Address, U256};
use aomi_sandbox::HttpRecord;
use aomi_sandbox::guard::{
    Account, Call, EvmCall, GuardModule, Instruction, Operation, Quote, Severity, SvmTransaction,
};
use aomi_spec::guards::package::{TableAction, TokenStandard};
use aomi_spec::guards::svm::SvmAction;
use aomi_spec::guards::{ArgCheck, PackageGuards, SupportedAction};
use base64::Engine;
use serde_json::{Value, json};

/// ERC-20 `approve(address,uint256)`.
const APPROVE: [u8; 4] = [0x09, 0x5e, 0xa7, 0xb3];

pub struct Legs<'a> {
    /// The release's guards: `guards.json`, or what `[contracts]` compiles to.
    pub guards: Option<&'a PackageGuards>,
    /// Its Rust guards.
    pub judges: Option<&'a GuardModule>,
    /// The HTTP replies of the call that staged them.
    pub records: &'a [HttpRecord],
    /// The case's wallets: who `$wallet` is.
    pub evm_wallet: Option<&'a str>,
    pub svm_wallet: Option<&'a str>,
    pub svm_cluster: Option<&'a str>,
}

/// One leg's findings.
#[derive(Default)]
struct Leg {
    rule: Option<String>,
    fails: Vec<String>,
    /// Broken `warn` checks: noted, never a fail.
    warns: Vec<String>,
    host: Vec<String>,
}

impl Leg {
    fn host(note: impl Into<String>) -> Self {
        Self {
            host: vec![note.into()],
            ..Self::default()
        }
    }

    fn instruction(
        &mut self,
        index: usize,
        row: &SvmAction,
        accounts: &[Value],
        wallet: Option<&str>,
    ) {
        self.rule.get_or_insert_with(|| row.guard_id.clone());
        let key = |at: usize| accounts.get(at).and_then(|a| a["pubkey"].as_str());
        let action = &row.action;
        for &at in &row.user_signers {
            match (key(at), wallet) {
                (Some(key), _) if key == row.program_id => {}
                (Some(key), Some(wallet)) if key == wallet => {}
                (Some(_), Some(_)) => self.fails.push(format!("instruction {index} {action}: account {at} is not the wallet")),
                (Some(_), None) => self.host.push(format!("instruction {index} {action}: account {at} must be the wallet; the case has no svm_wallet")),
                (None, _) => self.host.push(format!("instruction {index} {action}: account {at} is missing or unresolved")),
            }
        }
        for &at in &row.user_token_accounts {
            if key(at) != Some(row.program_id.as_str()) {
                self.host.push(format!("instruction {index} {action}: the owner of token account {at} is read from chain when staged"));
            }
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
        let notes: Vec<String> = self
            .fails
            .into_iter()
            .chain(self.warns)
            .chain(self.host)
            .collect();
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
                        "the package declares no [contracts] rows: Aomi's built-in rows decide when staged",
                    ),
                    (Some(guards), "evm-stage-tx") => self.evm(guards, tx),
                    (Some(guards), "svm-stage-ix") => self.svm(guards, tx),
                    _ => Leg::host("a whole Solana transaction: decoded and checked when staged"),
                };
                leg.json(index, stage)
            })
            .collect()
    }

    /// What the package's own guard `name` says of `operation`, staged by
    /// `tx`, and whether it says what it made sure of. A guard that cannot
    /// judge it here is the host's to run.
    fn judge(&self, leg: &mut Leg, name: &str, operation: Operation, tx: &Value) -> bool {
        let wallet = match &operation {
            Operation::Evm(_) => self.evm_wallet,
            Operation::Svm(_) => self.svm_wallet,
        };
        let (Some(judges), Some(wallet)) = (self.judges, wallet) else {
            leg.host
                .push(format!("guard {name} needs the wallet: the case has none"));
            return false;
        };
        let quote = (tx["evidence"].as_u64())
            .and_then(|seq| self.records.iter().find(|r| u64::from(r.seq) == seq))
            .and_then(|record| {
                Some(Quote {
                    host: record.host.clone(),
                    body: String::from_utf8(record.body.as_ref()?.to_vec()).ok()?,
                    transactions: Vec::new(),
                })
            });
        let call = Call {
            operation,
            wallet: wallet.to_owned(),
            wallets: [self.evm_wallet, self.svm_wallet]
                .into_iter()
                .flatten()
                .map(str::to_owned)
                .collect(),
            quote,
            now: now(),
        };
        match judges.check(name, &call) {
            Ok(report) => {
                for finding in report.findings {
                    match finding.severity {
                        Severity::Block => leg.fails.push(finding.message),
                        Severity::Warn => leg.warns.push(format!("warning: {}", finding.message)),
                    }
                }
                leg.host.extend(report.gaps);
                report.says.is_some()
            }
            Err(e) => {
                leg.host
                    .push(format!("guard {name} did not judge it here: {}", e.message));
                false
            }
        }
    }

    fn evm(&self, guards: &PackageGuards, tx: &Value) -> Leg {
        let args = &tx["args"];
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
        if selector == APPROVE {
            return spender(guards, chain_id, to, &data, value);
        }
        let rows = (guards.writes.iter())
            .filter(|row| row.chain_id == chain_id && row.target.eq_ignore_ascii_case(to));
        let row = (rows.clone())
            .find(|row| hex::decode(&row.selector).is_ok_and(|listed| listed == selector));
        let mut leg = row.map_or_else(Leg::default, |row| self.write(row, &data, value));
        // A guard judges every call to its contract. A function no row lists
        // is known only where a guard says what it made sure of.
        let mut known = row.is_some();
        if let Some(value) = value {
            let call = EvmCall {
                chain_id,
                to: to.to_owned(),
                value: value.to_string(),
                data: data.clone(),
            };
            let names: BTreeSet<&str> = rows.filter_map(|row| row.verify.as_deref()).collect();
            for name in names {
                known |= self.judge(&mut leg, name, Operation::Evm(call.clone()), tx);
            }
        }
        if !known {
            leg.host.push(format!(
                "no [contracts] write for 0x{} at {to} on chain {chain_id}: Aomi's built-in rows decide when staged",
                hex::encode(selector)
            ));
        }
        leg
    }

    /// A package write's own checks (the host's `check_rows` and
    /// `check_written` for a row with checks).
    fn write(&self, row: &SupportedAction, data: &[u8], value: Option<U256>) -> Leg {
        let mut leg = Leg {
            rule: Some(row.guard_id.clone()),
            ..Leg::default()
        };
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
        // A Rust guard answers for bytes after the arguments, such as a tag.
        let encoded = function.abi_encode_input(&values).ok();
        let tagged = row.verify.is_some();
        if !encoded.is_some_and(|abi| abi == data || (tagged && data.starts_with(&abi))) {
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
        check: &ArgCheck,
    ) {
        let needs_wallet = (check.expect.iter()).any(|expect| expect.contains(ArgCheck::WALLET));
        let wallet = match self.evm_wallet.map(str::parse).transpose() {
            Ok(wallet) => wallet,
            Err(_) if needs_wallet => {
                leg.fails.push("the case has an invalid evm_wallet".into());
                return;
            }
            Err(_) => None,
        };
        if check.holds(values, wallet, now()) {
            return;
        }
        let name = check.name(function);
        if self.evm_wallet.is_none() && needs_wallet {
            leg.host.push(format!(
                "{} argument {} {name} may need the wallet: the case has no evm_wallet",
                row.action, check.arg
            ));
            return;
        }
        let note = format!(
            "{} argument {} {name} is not {}",
            row.action,
            check.arg,
            check.wanted(function)
        );
        match check.action {
            TableAction::Block => leg.fails.push(note),
            TableAction::Warn => leg.warns.push(format!("warning: {note}")),
        }
    }

    fn svm(&self, guards: &PackageGuards, tx: &Value) -> Leg {
        let instructions = match &tx["args"]["instructions"] {
            Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
            value => value.clone(),
        };
        let Some(instructions) = instructions.as_array() else {
            return Leg::host("instructions not read here: checked when staged");
        };
        let Some(cluster) = self.svm_cluster else {
            return Leg::host(
                "the fixture has no active svm_cluster: the host selects instruction rows when staged",
            );
        };
        let cluster = if cluster == "mainnet" {
            "mainnet-beta"
        } else {
            cluster
        };
        let rows = guards
            .instructions
            .get(cluster)
            .map_or(&[][..], Vec::as_slice);
        let mut leg = Leg::default();
        let mut staged = Vec::new();
        let mut judged: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        for (i, ix) in instructions.iter().enumerate() {
            let program = ix["program_id"].as_str().unwrap_or_default();
            let data = ix["data_base64"]
                .as_str()
                .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
                .unwrap_or_default();
            let accounts = ix["accounts"].as_array().map_or(&[][..], Vec::as_slice);
            staged.push(Instruction {
                program: program.to_owned(),
                data: data.clone(),
                accounts: (accounts.iter())
                    .map(|account| Account {
                        address: account["pubkey"].as_str().map(str::to_owned),
                        owner: None,
                        signer: account["is_signer"] == true,
                        writable: account["is_writable"] == true,
                    })
                    .collect(),
            });
            let mut matching = rows
                .iter()
                .filter(|row| row.matches(program, &data))
                .peekable();
            if matching.peek().is_none() {
                leg.host.push(format!(
                    "instruction {i} ({program}): no [contracts] write; Aomi's built-in rows decide when staged"
                ));
                continue;
            }
            for row in matching {
                leg.instruction(i, row, accounts, self.svm_wallet);
                if let Some(guard) = &row.verify {
                    let at = judged.entry(guard).or_default();
                    at.extend(u32::try_from(i).ok().filter(|i| !at.contains(i)));
                }
            }
        }
        for (guard, at) in judged {
            let operation = Operation::Svm(SvmTransaction {
                cluster: cluster.to_owned(),
                instructions: staged.clone(),
                at,
            });
            self.judge(&mut leg, guard, operation, tx);
        }
        leg
    }
}

/// An `approve` to a spender: covered by a package's `approval_spender`
/// for this token, left to the catalogue for "any known ERC-20".
fn spender(
    guards: &PackageGuards,
    chain_id: u64,
    token_text: &str,
    data: &[u8],
    value: Option<U256>,
) -> Leg {
    // approve(address,uint256) has exactly two static words. Its address
    // word is left-padded with twelve zero bytes and its row is nonpayable.
    if value != Some(U256::ZERO) || data.len() != 68 || data[4..16] != [0; 12] {
        return Leg::host("approval needs canonical approve calldata and zero native value");
    }
    let Ok(token) = token_text.parse::<Address>() else {
        return Leg::host("invalid approval token address");
    };
    let spender = Address::from_slice(&data[16..36]);
    let mut declarations = guards
        .spenders
        .iter()
        .filter(|s| s.chain_id == chain_id && s.token == Some(token));
    let Some(row) = declarations.clone().find(|s| s.spender == spender) else {
        return Leg::host(format!(
            "no token-specific approval_spender {spender:#x}: the host checks the catalogue when staged"
        ));
    };
    if !matches!(row.standard, TokenStandard::Erc20 | TokenStandard::Erc721)
        || !declarations.all(|other| other.standard == row.standard)
    {
        return Leg::host("approval needs an unambiguous ERC-20 or ERC-721 token standard");
    }
    // A catalogue deployment can supply a token standard or additional
    // checks. An explicit package write can constrain the same selector.
    if guards.writes.iter().any(|r| {
        r.chain_id == chain_id
            && r.target.eq_ignore_ascii_case(token_text)
            && r.selector.eq_ignore_ascii_case("095ea7b3")
    }) {
        return Leg::host("a guard row also covers this approval when staged");
    }
    Leg {
        rule: Some("approval_spender".into()),
        ..Leg::default()
    }
}

fn now() -> u64 {
    (SystemTime::now().duration_since(UNIX_EPOCH)).map_or(0, |since| since.as_secs())
}

/// The staging host reads an optional decimal or hexadecimal wei string.
fn amount(value: &Value) -> Option<U256> {
    if value.is_null() {
        return Some(U256::ZERO);
    }
    let text = value.as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => U256::from_str_radix(hex, 16).ok(),
        None => U256::from_str_radix(text, 10).ok(),
    }
}

/// The calldata `evm_stage_tx` stages from its `data` argument, read as
/// the host reads it: `{raw}`, `{signature, args}` (with an empty `raw`
/// beside them), `{encode: {signature, args}}`, or a `0x` string.
fn calldata(data: &Value) -> Result<Vec<u8>, String> {
    let raw = |text: &str| {
        let text = text.trim();
        let body = text
            .strip_prefix("0x")
            .or_else(|| text.strip_prefix("0X"))
            .unwrap_or(text);
        hex::decode(body).map_err(|e| e.to_string())
    };
    match data {
        Value::String(text) if text.trim_start().starts_with('{') => {
            calldata(&serde_json::from_str(text).map_err(|e| e.to_string())?)
        }
        Value::String(text) if text.trim().starts_with("0x") || text.trim().starts_with("0X") => {
            raw(text)
        }
        Value::String(_) => Err("string calldata requires a hex prefix".into()),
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
            if let Some(call) = object.get("encode").filter(|v| !v.is_null()) {
                if object.get("raw").is_some_and(|v| {
                    !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty())
                }) {
                    return Err("data contains both raw and encode".into());
                }
                #[derive(serde::Deserialize)]
                struct EncodedCall {
                    signature: String,
                    #[serde(alias = "arguments")]
                    args: Vec<Value>,
                }
                let call: EncodedCall =
                    serde_json::from_value(call.clone()).map_err(|e| e.to_string())?;
                return encode(&call.signature, &call.args);
            }
            raw(object
                .get("raw")
                .and_then(Value::as_str)
                .ok_or("data needs raw or encode")?)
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
            checks: Some(checks),
            verify: None,
        };
        let wallet = ArgCheck {
            arg: 0,
            path: Vec::new(),
            expect: vec![ArgCheck::WALLET.into()],
            action: TableAction::Block,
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
        check_on(&guards(), Some("mainnet-beta"), prepared)
    }

    fn check_on(guards: &PackageGuards, cluster: Option<&str>, prepared: &Value) -> Value {
        let legs = Legs {
            guards: Some(guards),
            judges: None,
            records: &[],
            evm_wallet: Some(WALLET),
            svm_wallet: Some(SVM_WALLET),
            svm_cluster: cluster,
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

    /// The package's own guard judges the leg with the reply it rests on.
    #[test]
    fn a_named_guard_judges_the_leg() {
        let wasm = include_bytes!("../../sandbox/tests/fixtures/guards.wasm");
        let judges = aomi_sandbox::guard::Guards::new(None).unwrap();
        let judges = judges.load(wasm).unwrap();
        let mut guards = guards();
        guards.writes[0].verify = Some("recipient".into());
        guards.writes[0].checks = Some(Vec::new());
        let result = |guards: &PackageGuards, to: &str, evidence: Value| {
            let data = json!({ "signature": "swap(address,uint256)", "args": [to, "5"] });
            let mut tx = evm(ROUTER, data, "0");
            tx["txs"][0]["evidence"] = evidence;
            let records = [HttpRecord {
                seq: 3,
                host: "api.test".into(),
                method: "GET".into(),
                path: "/quote".into(),
                status: 200,
                body_sha256: [0; 32],
                body: Some(br#"{"amount":"5"}"#.as_slice().into()),
                received_at: SystemTime::now(),
                venue_time_ms: None,
            }];
            Legs {
                guards: Some(guards),
                judges: Some(&judges),
                records: &records,
                evm_wallet: Some(WALLET),
                svm_wallet: None,
                svm_cluster: None,
            }
            .check(&tx)
            .remove(0)["result"]
                .clone()
        };
        assert_eq!(result(&guards, WALLET, json!(3)), "pass");
        assert_eq!(result(&guards, WALLET, Value::Null), "host");
        assert_eq!(result(&guards, TOKEN, json!(3)), "fail");

        // The guard answers for a function the contract does not list, where
        // it says what it made sure of.
        guards.writes[0].selector = "00000000".into();
        assert_eq!(result(&guards, WALLET, json!(3)), "pass");
        assert_eq!(result(&guards, TOKEN, json!(3)), "fail");
        guards.writes[0].verify = Some("order".into());
        assert_eq!(result(&guards, WALLET, json!(3)), "host");
    }

    #[test]
    fn a_write_to_someone_else_fails() {
        let data = json!({ "signature": "swap(address,uint256)", "args": [TOKEN, "5"] });
        let leg = check(&evm(ROUTER, data, "0"));
        assert_eq!(leg["result"], "fail", "{leg}");
        assert_eq!(leg["notes"][0], "swap argument 0  is not the wallet");
    }

    #[test]
    fn wallet_checks_distinguish_missing_and_invalid_wallets() {
        let mut guards = guards();
        let data = json!({ "signature": "swap(address,uint256)", "args": [TOKEN, "5"] });
        let prepared = evm(ROUTER, data, "0");
        let result = |guards: &PackageGuards, evm_wallet| {
            Legs {
                guards: Some(guards),
                judges: None,
                records: &[],
                evm_wallet,
                svm_wallet: None,
                svm_cluster: None,
            }
            .check(&prepared)
            .remove(0)
        };
        assert_eq!(result(&guards, None)["result"], "host");
        let invalid = result(&guards, Some("invalid"));
        assert_eq!(invalid["result"], "fail");
        assert_eq!(invalid["notes"][0], "the case has an invalid evm_wallet");

        guards.writes[0].checks.as_mut().unwrap()[0]
            .expect
            .push(TOKEN.into());
        assert_eq!(result(&guards, None)["result"], "pass");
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
    fn approve_requires_one_matching_token_standard() {
        let mut guards = guards();
        let data = json!({"signature": "approve(address,uint256)", "args": [ROUTER, "5"]});
        let tx = evm(TOKEN, data, "0");
        for (standard, expected) in [
            (TokenStandard::Erc20, "pass"),
            (TokenStandard::Erc721, "pass"),
            (TokenStandard::Erc1155, "host"),
        ] {
            guards.spenders[0].standard = standard;
            assert_eq!(check_on(&guards, None, &tx)["result"], expected);
        }
        let mut other = guards.spenders[0].clone();
        other.spender = WALLET.parse().unwrap();
        other.standard = TokenStandard::Erc721;
        guards.spenders[0].standard = TokenStandard::Erc20;
        guards.spenders.push(other);
        assert_eq!(check_on(&guards, None, &tx)["result"], "host");
        guards.spenders.pop();
        guards.spenders[0].token = None;
        assert_eq!(check_on(&guards, None, &tx)["result"], "host");
    }

    #[test]
    fn approve_requires_zero_value_and_canonical_bytes() {
        let data = format!("0x095ea7b3{:0>64}{:064x}", &ROUTER[2..], 5);
        for (raw, value) in [
            (data.clone(), "1"),
            (data.clone(), "invalid"),
            (data.clone(), ""),
            (format!("0x{data}"), "0"),
            (format!("{data}00"), "0"),
            (data[..data.len() - 2].to_owned(), "0"),
            (data.replacen("b300", "b3ff", 1), "0"),
        ] {
            let tx = evm(TOKEN, json!({"raw":raw}), value);
            assert_eq!(check(&tx)["result"], "host", "{tx}");
        }
    }

    #[test]
    fn approve_reads_the_staged_value_and_calldata_forms() {
        let approve = json!({"signature": "approve(address,uint256)", "args": [ROUTER, "5"]});
        let mut tx = evm(TOKEN, json!({"encode": approve}), " 0X00 ");
        assert_eq!(check(&tx)["result"], "pass");
        tx["txs"][0]["args"]["value"] = Value::Null;
        assert_eq!(check(&tx)["result"], "pass");
        tx["txs"][0]["args"]["value"] = json!(0);
        assert_eq!(check(&tx)["result"], "host");
        tx["txs"][0]["args"]["value"] = json!("0");
        tx["txs"][0]["args"]["data"]["raw"] = json!("0xdeadbeef");
        assert_eq!(check(&tx)["result"], "host");
    }

    #[test]
    fn calls_no_row_declares_are_the_hosts() {
        let leg = check(&evm(TOKEN, json!({ "raw": "0xdeadbeef" }), "0"));
        assert_eq!(leg["result"], "host");
    }

    const PROGRAM: &str = "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD";
    const SVM_WALLET: &str = "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi";
    const FOREIGN: &str = "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin";

    fn instruction(keys: &[&str]) -> Value {
        let accounts: Vec<_> = keys
            .iter()
            .map(|key| json!({"pubkey":key, "is_signer":true, "is_writable":true}))
            .collect();
        let ixs = json!([{"program_id":PROGRAM, "accounts":accounts, "data_base64":"AQID"}]);
        json!({"txs":[{"stage":"svm-stage-ix", "args":{"instructions":ixs.to_string()}}]})
    }

    #[test]
    fn a_solana_signer_must_be_the_wallet() {
        assert_eq!(check(&instruction(&[SVM_WALLET]))["result"], "pass");
        assert_eq!(check(&instruction(&[FOREIGN]))["result"], "fail");
    }

    #[test]
    fn solana_checks_overlapping_rows_only_on_the_active_cluster() {
        let mut guards = guards();
        let rows = guards.instructions.get_mut("mainnet-beta").unwrap();
        let mut longer = rows[0].clone();
        longer.discriminator = "010203".into();
        longer.user_signers = vec![1];
        longer.action = "deposit_checked".into();
        rows.push(longer);
        let devnet = vec![rows[0].clone()];
        guards.instructions.insert("devnet".into(), devnet);
        let tx = instruction(&[SVM_WALLET, FOREIGN]);
        let leg = check_on(&guards, Some("mainnet-beta"), &tx);
        assert_eq!(check_on(&guards, Some("mainnet"), &tx), leg);
        assert_eq!(leg["result"], "fail", "{leg}");
        assert_eq!(
            leg["notes"][0],
            "instruction 0 deposit_checked: account 1 is not the wallet"
        );
        assert_eq!(check_on(&guards, Some("devnet"), &tx)["result"], "pass");
        for cluster in [None, Some("testnet")] {
            assert_eq!(check_on(&guards, cluster, &tx)["result"], "host");
        }
    }

    #[test]
    fn solana_program_id_omits_an_optional_anchor_account() {
        let mut guards = guards();
        let row = &mut guards.instructions.get_mut("mainnet-beta").unwrap()[0];
        row.user_token_accounts = vec![1];
        for (keys, expected) in [
            ([PROGRAM, PROGRAM], "pass"),
            ([PROGRAM, FOREIGN], "host"),
            ([FOREIGN, PROGRAM], "fail"),
        ] {
            let leg = check_on(&guards, Some("mainnet-beta"), &instruction(&keys));
            assert_eq!(leg["result"], expected, "{leg}");
        }
    }
}
