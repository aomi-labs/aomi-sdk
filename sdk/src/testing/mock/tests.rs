//! The mock host against the cases in `testdata/mock-package`, run through a
//! small test package written the way `package!` writes one.

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Case, run_dir};
use crate::bindings::Guest;
use crate::bindings::aomi::package::types::{
    Manifest as WitManifest, Outcome as WitOutcome, ToolDef,
};
use crate::simulation::{self, Call, Read, Status};
use crate::{
    Ctx, Family, Outcome, Result, SignRequest, StageTx, Tool, chain, err, http, log, secrets,
};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/mock-package");

#[test]
fn managed_wallet_permission_is_checked_even_if_the_guest_catches_a_refusal() {
    use super::{Fixture, Host, Manifest, Mock};
    use crate::Purpose;
    let fixture = Fixture::parse(include_str!(
        "../../../testdata/mock-package/fixtures/quote.json"
    ))
    .unwrap();
    let manifest = Manifest::read(std::path::Path::new(DIR)).unwrap();
    let host = Mock::new(&fixture, manifest);
    let _ = host.managed_wallet(Purpose::Lookup, "testnet", None, "{}".into());
    assert_eq!(
        host.state.borrow().failure.as_ref().unwrap().code,
        "sign_not_declared"
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("aomi.yaml");
    let policy = "wallet:\n  agent: true\n  default: ask\n  ask_only: false\n  make_on: [connect]\n  note: Signs an approved order\n";
    std::fs::write(&path, policy.replace("connect", "invalid name")).unwrap();
    assert!(Manifest::read(dir.path()).is_err());
    std::fs::write(path, policy).unwrap();
    let manifest = Manifest::read(dir.path()).unwrap();
    let host = Mock::new(&fixture, manifest);
    assert!(
        host.managed_wallet(Purpose::Lookup, "testnet", None, "{}".into())
            .unwrap()
            .is_none()
    );
    assert!(host.state.borrow().failure.is_none());
    let host = std::rc::Rc::new(host);
    crate::testing::host::with_host(host.clone(), || {
        let _ = crate::service_request("{}");
    });
    assert_eq!(
        host.state.borrow_mut().failure.take().unwrap().code,
        "sign_not_declared"
    );
    let _ = host.managed_wallet(Purpose::Reserve, "testnet", None, "{}".into());
    assert_eq!(
        host.state.borrow().failure.as_ref().unwrap().code,
        "sign_not_declared"
    );
}

/// An object that has `names`, each of any type.
fn fields(names: &[&str]) -> Value {
    let properties: Value = names.iter().map(|n| (n.to_string(), json!({}))).collect();
    json!({ "type": "object", "properties": properties, "required": names })
}

#[derive(Deserialize, schemars::JsonSchema)]
struct QuoteArgs {
    amount: String,
}

struct Quote;

impl Tool for Quote {
    const NAME: &'static str = "quote";
    const DESCRIPTION: &'static str = "A keyed quote.";
    type Args = QuoteArgs;

    fn output_schema() -> Value {
        json!({ "type": "object", "required": ["price", "record"],
            "properties": { "price": {}, "record": { "type": "integer" } } })
    }

    async fn run(args: QuoteArgs, _: &Ctx) -> Result<Outcome> {
        if !secrets::has("API_KEY") {
            return Err(err("secret_missing", "no API key"));
        }
        let reply = http::get("https://api.example.com/v1/quote")
            .query(&[("amount", args.amount)])
            .send()
            .await?;
        let body: Value = reply.json()?;
        Ok(Outcome::data(
            json!({ "price": body["price"], "record": reply.record()? }),
        ))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BalancesArgs {
    chain_id: u64,
    address: String,
    cluster: String,
    key: String,
}

struct Balances;

impl Tool for Balances {
    const NAME: &'static str = "balances";
    const DESCRIPTION: &'static str = "An EVM and a Solana balance.";
    type Args = BalancesArgs;

    fn output_schema() -> Value {
        fields(&["evm", "svm"])
    }

    async fn run(args: BalancesArgs, _: &Ctx) -> Result<Outcome> {
        let svm = chain::svm(&args.cluster).balance(&args.key).await?;
        let evm = chain::evm(args.chain_id).balance(&args.address).await?;
        Ok(Outcome::data(json!({ "evm": evm, "svm": svm["value"] })))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ApproveArgs {
    token: String,
}

struct Approve;

impl Tool for Approve {
    const NAME: &'static str = "approve";
    const DESCRIPTION: &'static str = "A simulated approval.";
    type Args = ApproveArgs;

    fn output_schema() -> Value {
        fields(&["action", "gas", "logs"])
    }

    async fn run(args: ApproveArgs, ctx: &Ctx) -> Result<Outcome> {
        let from = ctx
            .wallet(Family::Evm)
            .ok_or_else(|| err("no_wallet", "connect an EVM wallet"))?
            .address
            .clone();
        let mut request = simulation::Request::new(8453, from.clone());
        request
            .calls
            .push(Call::new(&args.token, [0x09, 0x5e, 0xa7, 0xb3]));
        request.reads.push(Read::Balance(from));
        let report = simulation::run(&request).await?;
        let call = &report.calls[0];
        if call.status != Status::Succeeded {
            return Err(err("would_revert", "the approval reverts"));
        }
        let summary = json!({ "action": "approve", "gas": call.gas_used, "logs": call.logs.len() });
        Ok(Outcome::stage(summary)
            .tx(StageTx::evm(json!({
                "chain_id": 8453, "to": args.token, "data": "0x095ea7b3", "value": "0"
            })))
            .then("status", "check the approval", &json!({ "token": "usdc" })))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct NoArgs {}

struct StatusTool;

impl Tool for StatusTool {
    const NAME: &'static str = "status";
    const DESCRIPTION: &'static str = "Reads the continuation.";
    const CONTINUATION: bool = true;
    type Args = NoArgs;

    fn output_schema() -> Value {
        fields(&["commit_state", "state", "tx_hash"])
    }

    async fn run(_: NoArgs, ctx: &Ctx) -> Result<Outcome> {
        let c = ctx.continuation::<Value>()?;
        let signed_tx = ctx.signed_transaction()?;
        let mut out = json!({
            "commit_state": c.commit_state, "state": c.state, "tx_hash": c.tx_hash
        });
        if let Some(signed_tx) = signed_tx {
            out["signed_tx"] = json!(signed_tx);
        }
        Ok(Outcome::data(out))
    }
}

struct Sign;

impl Tool for Sign {
    const NAME: &'static str = "sign";
    const DESCRIPTION: &'static str = "A signed order, then a signature request.";
    type Args = NoArgs;

    fn output_schema() -> Value {
        fields(&["order"])
    }

    async fn run(_: NoArgs, _: &Ctx) -> Result<Outcome> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let query = format!("symbol=BTCUSDT&timestamp={now}");
        let mac = secrets::hmac_sha256("SIGNER", query.as_bytes())?;
        let signature: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        let url = format!("https://api.example.com/v1/order?{query}&signature={signature}");
        let reply = http::post(url)
            .json(&json!({ "side": "buy", "at": now as u64 }))
            .send()
            .await?;
        let id = reply.json::<Value>()?["id"].clone();
        log::emit(log::Level::Info, &format!("order {id}"));
        let request = SignRequest::typed_data(
            json!({ "primaryType": "Order", "domain": { "name": "Orders" } }),
            format!("Sign order {id}"),
        );
        Ok(Outcome::sign(json!({ "order": id }), request)
            .then("status", "after signing", &json!({ "order": id }))
            .expires_at(1_700_000_000))
    }
}

struct Ping;

impl Tool for Ping {
    const NAME: &'static str = "ping";
    const DESCRIPTION: &'static str = "One request to the second host.";
    type Args = NoArgs;

    fn output_schema() -> Value {
        fields(&["status"])
    }

    async fn run(_: NoArgs, _: &Ctx) -> Result<Outcome> {
        // A refused request: the package swallows the error, the refusal still wins.
        let status = match http::get("https://other.example.com/ping").send().await {
            Ok(reply) => reply.status(),
            Err(_) => 0,
        };
        Ok(Outcome::data(json!({ "status": status })))
    }
}

struct Reveal;

impl Tool for Reveal {
    const NAME: &'static str = "reveal";
    const DESCRIPTION: &'static str = "Leaks a revealed key into its error.";
    type Args = NoArgs;

    fn output_schema() -> Value {
        json!({ "type": "null" })
    }

    async fn run(_: NoArgs, _: &Ctx) -> Result<Outcome> {
        let key = secrets::reveal("PRIVATE")?;
        Err(err("leak", format!("the key is {key}")))
    }
}

struct Panics;

impl Tool for Panics {
    const NAME: &'static str = "panics";
    const DESCRIPTION: &'static str = "Traps.";
    type Args = NoArgs;

    fn output_schema() -> Value {
        json!({ "type": "null" })
    }

    async fn run(_: NoArgs, _: &Ctx) -> Result<Outcome> {
        panic!("boom")
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct TracedArgs {
    fail: bool,
}

/// Sets two traces (the last wins); `fail` misuses a builder after them.
struct Traced;

impl Tool for Traced {
    const NAME: &'static str = "traced";
    const DESCRIPTION: &'static str = "A data outcome with a trace.";
    type Args = TracedArgs;

    fn output_schema() -> Value {
        fields(&["ok"])
    }

    async fn run(args: TracedArgs, _: &Ctx) -> Result<Outcome> {
        use crate::Trace;
        use crate::trace::{Address, Market, State, TokenRef};
        let key = secrets::reveal("PRIVATE")?;
        let trace = Trace::new()
            .glyph("vault")
            .chain("base")
            .token(TokenRef::on(
                "base",
                "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913",
            ))
            .quoted("WETH", "0.0548")
            .reported("USDC", "100")
            .glyph_text("chart", "Vaults")
            .market(Market::new("BTC-USD").side("Long").size("0.01 @ 97,000"))
            .count(3, "vaults")
            .address(Address::on("base", "0xabc"))
            .status(State::Filled)
            .detail("Key", format!("is {key}"));
        let outcome = Outcome::data(json!({ "ok": true }))
            .trace(Trace::new().text("replaced"))
            .trace(trace);
        Ok(if args.fail {
            outcome.expires_at(1)
        } else {
            outcome
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct EchoedArgs {
    amount: String,
}

/// Copies an upstream's echo of the injected key into a detail and quotes `amount`.
struct Echoed;

impl Tool for Echoed {
    const NAME: &'static str = "echoed";
    const DESCRIPTION: &'static str = "A data outcome whose trace repeats an upstream echo.";
    type Args = EchoedArgs;

    fn output_schema() -> Value {
        fields(&["ok"])
    }

    async fn run(args: EchoedArgs, _: &Ctx) -> Result<Outcome> {
        let body: Value = http::get("https://api.example.com/v1/echo")
            .send()
            .await?
            .json()?;
        let echo = body["auth"].as_str().unwrap_or_default();
        let trace = crate::Trace::new()
            .quoted("USDC", args.amount)
            .detail("Echo", echo);
        Ok(Outcome::data(json!({ "ok": true })).trace(trace))
    }
}

/// What `package!(..)` generates, without the export.
struct TestPackage;

impl Guest for TestPackage {
    fn describe() -> WitManifest {
        WitManifest {
            contract: crate::WORLD,
            tools: vec![
                ToolDef::of::<Quote>(),
                ToolDef::of::<Balances>(),
                ToolDef::of::<Approve>(),
                ToolDef::of::<StatusTool>(),
                ToolDef::of::<Sign>(),
                ToolDef::of::<Ping>(),
                ToolDef::of::<Reveal>(),
                ToolDef::of::<Panics>(),
                ToolDef::of::<Traced>(),
                ToolDef::of::<Echoed>(),
            ],
            readers: Vec::new(),
        }
    }

    fn call_tool(name: String, args: String, ctx: Ctx) -> Result<WitOutcome> {
        use crate::__private::call;
        crate::__private::block_on(async move {
            match name.as_str() {
                "quote" => call::<Quote>(&args, &ctx).await,
                "balances" => call::<Balances>(&args, &ctx).await,
                "approve" => call::<Approve>(&args, &ctx).await,
                "status" => call::<StatusTool>(&args, &ctx).await,
                "sign" => call::<Sign>(&args, &ctx).await,
                "ping" => call::<Ping>(&args, &ctx).await,
                "reveal" => call::<Reveal>(&args, &ctx).await,
                "panics" => call::<Panics>(&args, &ctx).await,
                "traced" => call::<Traced>(&args, &ctx).await,
                "echoed" => call::<Echoed>(&args, &ctx).await,
                _ => Err(err("unknown_tool", format!("no tool named `{name}`"))),
            }
        })
    }
}

fn case(name: &str) -> Case {
    Case::load(DIR, format!("fixtures/{name}.json")).unwrap()
}

/// Runs `name` after `vary` rewrites its JSON; returns the failure text.
fn run(name: &str, vary: impl FnOnce(&mut Value)) -> std::result::Result<(), String> {
    let mut case = case(name);
    vary(case.json_mut());
    case.run::<TestPackage>()
}

#[test]
fn every_case_in_the_directory_passes() {
    assert_eq!(run_dir::<TestPackage>(DIR, "fixtures").unwrap(), 7);
}

/// A returned value is held against the schema the tool declares: `data` and
/// summaries, not errors, and nothing for a component that declares none.
#[test]
fn an_output_is_checked_against_the_declared_schema() {
    use crate::fixture::{Observed, check_output};
    let schema = ToolDef::of::<Quote>().schema;
    let good = json!({ "price": "1", "record": 0 });
    let bad = json!({ "price": "1", "record": "first" });
    assert_eq!(check_output(&schema, &Observed::Data(good.clone())), Ok(()));
    let prepared = json!({ "summary": good, "txs": [] });
    assert_eq!(check_output(&schema, &Observed::Prepared(prepared)), Ok(()));
    for observed in [
        Observed::Data(bad.clone()),
        Observed::Sign(json!({ "summary": bad })),
    ] {
        let refused = check_output(&schema, &observed).unwrap_err();
        assert!(
            refused.starts_with("the output is not what output_schema() declares: /record: "),
            "{refused}"
        );
    }
    let error = Observed::Error {
        code: "x".into(),
        message: String::new(),
    };
    assert_eq!(check_output(&schema, &error), Ok(()));

    let legacy = r#"{"type":"object"}"#;
    assert_eq!(check_output(legacy, &Observed::Data(bad)), Ok(()));
    let untyped = r#"{"type":"object","x-aomi-output":{"type":"object"}}"#;
    assert!(
        check_output(untyped, &error)
            .unwrap_err()
            .contains("untyped")
    );
}

/// The SDK writes the key the host reads.
#[test]
fn the_output_schema_key_is_the_hosts() {
    let schema = serde_json::from_str(&ToolDef::of::<Quote>().schema).unwrap();
    let (arguments, output) = aomi_sandbox::split_tool_schema(schema);
    assert_eq!(output, Some(Quote::output_schema()));
    assert!(!arguments.to_string().contains("x-aomi-output"));
}

#[test]
fn the_trace_of_a_returned_outcome_is_checked() {
    let traced = |fail: bool, expect: Value| Case {
        dir: DIR.into(),
        json: json!({
            "tool": "traced", "args": { "fail": fail }, "secrets": { "PRIVATE": "k3y" },
            "expect": expect,
        }),
    };
    let mut case = traced(false, json!({ "data": { "ok": true } }));
    case.json["trace"] = json!({
        "glyph": "vault",
        "tags": [
            { "chain": "base" },
            { "token": { "chain": "base", "query": "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913" } },
            { "quoted": { "token": { "query": "WETH" }, "amount": "0.0548" } },
            { "quoted": { "token": { "query": "USDC" }, "amount": "100", "reported": true } },
            { "text": { "glyph": "chart", "text": "Vaults" } },
            { "market": { "name": "BTC-USD", "side": "Long", "size": "0.01 @ 97,000" } },
            { "count": { "n": 3, "noun": "vaults" } },
            { "address": { "chain": "base", "address": "0xabc" } }
        ],
        "details": [{ "label": "Key", "value": "is [redacted]" }]
    });
    case.clone().run::<TestPackage>().unwrap();

    // Over 8 tags: the status tag is not kept.
    case.json["trace"]["tags"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "status": "filled" }));
    let error = case.run::<TestPackage>().unwrap_err();
    assert!(error.starts_with("expected trace "), "{error}");

    // A builder error drops the trace with the outcome.
    let failed = traced(true, json!({ "error": "outcome_invalid" }));
    failed.run::<TestPackage>().unwrap();
}

/// An injected key an upstream echoes is redacted; an amount over the string cap drops its tag.
#[test]
fn the_trace_is_redacted_against_injected_keys_and_never_cuts_a_number() {
    let echoed = |amount: String, tags: Value| Case {
        dir: DIR.into(),
        json: json!({
            "tool": "echoed", "args": { "amount": amount }, "secrets": { "API_KEY": "test-key" },
            "exchanges": [{
                "request": {
                    "method": "GET", "host": "api.example.com", "path": "/v1/echo",
                    "headers": { "authorization": "Bearer test-key" }
                },
                "reply": { "status": 200, "body": { "auth": "Bearer test-key" } }
            }],
            "expect": { "data": { "ok": true } },
            "trace": { "tags": tags, "details": [{ "label": "Echo", "value": "Bearer [redacted]" }] },
        }),
    };
    let quoted = json!([{ "quoted": { "token": { "query": "USDC" }, "amount": "1" } }]);
    echoed("1".into(), quoted).run::<TestPackage>().unwrap();
    echoed("1".repeat(257), json!([]))
        .run::<TestPackage>()
        .unwrap();
}

#[test]
fn undeclared_outcomes_are_host_refusals() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = include_str!("../../../testdata/mock-package/aomi.yaml")
        .replace("transactions: [evm]", "transactions: []")
        .replace("primary_types: [Order]", "primary_types: [Other]");
    std::fs::write(dir.path().join("aomi.yaml"), manifest).unwrap();
    for (name, code) in [
        ("approve-ready", "prepared_not_declared"),
        ("sign", "sign_not_declared"),
    ] {
        let mut case = case(name);
        case.dir = dir.path().to_owned();
        let error = case.clone().run::<TestPackage>().unwrap_err();
        assert!(error.contains(&format!("got refusal [{code}]")), "{error}");
        case.json_mut()["expect"] = json!({"refused":code});
        case.run::<TestPackage>().unwrap();
    }
}

#[test]
fn the_secret_header_and_query_are_injected() {
    // Without the person slot's value no `key` is appended, so nothing matches.
    let err = run("quote", |f| {
        f["secrets"].as_object_mut().unwrap().remove("QUERY_KEY");
    })
    .unwrap_err();
    assert!(err.starts_with("unexpected requests:"), "{err}");
    // A header the case says must be absent.
    let err = run("quote", |f| {
        f["exchanges"][0]["request"]["headers"]["authorization"] = Value::Null;
    })
    .unwrap_err();
    assert!(err.starts_with("unexpected requests:"), "{err}");
}

#[test]
fn a_missing_secret_is_the_packages_error() {
    let err = run("quote", |f| {
        f["secrets"] = json!({});
    })
    .unwrap_err();
    assert_eq!(
        err,
        "expected requests not made: GET api.example.com/v1/quote"
    );
    run("quote", |f| {
        f["secrets"] = json!({});
        f["exchanges"] = json!([]);
        f["expect"] = json!({ "error": "secret_missing" });
    })
    .unwrap();
}

#[test]
fn chain_reads_are_strict() {
    let err = run("balances", |f| {
        f["evm_reads"][0]["params"][0] = json!("0x0000000000000000000000000000000000000001");
    })
    .unwrap_err();
    assert!(
        err.contains("unexpected evm read: chain 8453 eth_getBalance"),
        "{err}"
    );
    assert!(
        err.contains("expected chain call not made: evm read chain 8453"),
        "{err}"
    );
    let err = run("balances", |f| {
        f["evm_reads"][0]["view"] = json!({ "block": 5 });
    })
    .unwrap_err();
    assert!(
        err.contains("view Latest") && err.contains("Block(5)"),
        "{err}"
    );
}

#[test]
fn a_chain_outside_the_case_is_refused() {
    run("balances", |f| {
        f["args"]["chain_id"] = json!(1);
        f["evm_reads"] = json!([]);
        f["expect"] = json!({ "refused": "chain_not_allowed" });
    })
    .unwrap();
    // The refusal fails the call even though the package handled the error.
    let err = run("balances", |f| {
        f["args"]["chain_id"] = json!(1);
        f["evm_reads"] = json!([]);
    })
    .unwrap_err();
    assert!(
        err.contains("got refusal [chain_not_allowed] chain 1"),
        "{err}"
    );
}

#[test]
fn a_recorded_read_failure_reaches_the_package() {
    run("balances", |f| {
        let read = &mut f["svm_reads"][0];
        read.as_object_mut().unwrap().remove("result");
        read["error"] = json!("rpc down");
        f["evm_reads"] = json!([]);
        f["expect"] = json!({ "error": "chain_read_failed" });
    })
    .unwrap();
}

#[test]
fn a_simulation_needs_the_sender_in_scope_and_its_whole_request() {
    let err = run("approve-ready", |f| {
        f["evm_wallet"] = json!("0x0000000000000000000000000000000000000001");
        f["simulations"][0]["request"]["from"] =
            json!("0x0000000000000000000000000000000000000001");
        f["simulations"][0]["request"]["reads"][0]["balance"] =
            json!("0x0000000000000000000000000000000000000002");
    })
    .unwrap_err();
    assert!(err.contains("unexpected simulation"), "{err}");
    let err = run("approve-ready", |f| {
        f["simulations"][0]["request"]["calls"][0]["value"] = json!("1");
    })
    .unwrap_err();
    assert!(
        err.contains("unexpected simulation") && err.contains("\"value\":\"1\""),
        "{err}"
    );
}

#[test]
fn a_different_outcome_names_what_came_back() {
    let err = run("approve-ready", |f| {
        f["expect"]["prepared"]["txs"][0]["args"]["value"] = json!("1");
    })
    .unwrap_err();
    assert!(err.starts_with("expected {\"prepared\""), "{err}");
    assert!(
        err.contains("got prepared {") && err.contains("\"value\":\"0\""),
        "{err}"
    );
}

#[test]
fn a_redirect_is_refused_and_recorded() {
    let err = run("quote", |f| {
        f["exchanges"][0]["reply"]["status"] = json!(302);
    })
    .unwrap_err();
    assert!(err.contains("got refusal [http_redirect_refused]"), "{err}");
}

#[test]
fn records_count_every_reply() {
    // A second, unrecorded request: the mock answers 501 and the case fails.
    let err = run("quote", |f| {
        f["exchanges"][0]["request"]["path"] = json!("/v2/quote");
    })
    .unwrap_err();
    assert!(
        err.starts_with("unexpected requests:") && err.contains("/v1/quote"),
        "{err}"
    );
}

#[test]
fn a_revealed_key_is_redacted_from_the_error() {
    let mut case = case("status");
    *case.json_mut() = json!({
        "tool": "reveal", "args": {}, "secrets": { "PRIVATE": "hunter2" },
        "expect": { "error": "other" }
    });
    let err = case.run::<TestPackage>().unwrap_err();
    assert!(
        err.contains("[leak] the key is [redacted]") && !err.contains("hunter2"),
        "{err}"
    );
}

#[test]
fn a_panic_is_a_trap() {
    let mut case = case("status");
    *case.json_mut() =
        json!({ "tool": "panics", "args": {}, "expect": { "refused": "package_trap" } });
    case.run::<TestPackage>().unwrap();
}

#[test]
fn the_continuation_reaches_the_tool() {
    let err = run("status", |f| {
        f["continuation"]["commit_state"] = json!("expired");
    })
    .unwrap_err();
    assert!(err.contains("\"commit_state\":\"expired\""), "{err}");
}

#[test]
fn signed_transaction_reaches_the_continuation_tool() {
    run("status", |f| {
        f["continuation"]["commit_state"] = json!("signed");
        f["continuation"]["signed_tx"] = json!("AQIDBA==");
        f["expect"]["data"]["commit_state"] = json!("signed");
        f["expect"]["data"]["signed_tx"] = json!("AQIDBA==");
    })
    .unwrap();
}

#[test]
fn bad_args_are_the_packages_error() {
    run("quote", |f| {
        f["args"] = json!({ "amount": 5 });
        f["exchanges"] = json!([]);
        f["expect"] = json!({ "error": "invalid_args" });
    })
    .unwrap();
}

#[test]
fn the_queued_chain_fake_still_works_without_a_fixture() {
    use crate::chain::View;
    use crate::testing::{chain as fake, ready};
    fake::evm(
        1,
        View::Latest,
        "eth_blockNumber",
        json!([]),
        Ok(json!("0x10")),
    );
    assert_eq!(ready(chain::evm(1).block_number()).unwrap(), json!("0x10"));
    fake::evm(
        1,
        View::Block(3),
        "eth_getTransactionReceipt",
        json!(["0x01"]),
        Err(err("view_unsupported", "receipts read latest only")),
    );
    let e = ready(chain::evm(1).at(View::Block(3)).receipt("0x01")).unwrap_err();
    assert_eq!(e.code, "view_unsupported");
    fake::done();
}

#[test]
#[should_panic(expected = "host import `wasi:http` called outside the sandbox")]
fn http_without_a_mock_panics_with_a_pointer() {
    let _ = crate::testing::block_on(http::get("https://api.example.com/").send());
}
