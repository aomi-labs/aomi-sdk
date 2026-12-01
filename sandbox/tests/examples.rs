//! P1: the SDK's two example packages, built from aomi-sdk, run in the host.

mod common;

use std::sync::Arc;

use aomi_sandbox::{
    CallContext, CallOutput, Chain, Error, ErrorCode, HostServices, Outcome, PackageConfig,
    PackageModule, ReadReply, Sandbox, SecretOwner, SimRequest, SimResult, View,
};
use common::{Seen, mock, reply};
use serde_json::{Value, json};

const HELLO_READER: &[u8] = include_bytes!("fixtures/hello_reader.wasm");
const HELLO_READER_TOML: &str = include_str!("fixtures/hello_reader.aomi.toml");
const KEYED_HEADER: &[u8] = include_bytes!("fixtures/keyed_header.wasm");
const KEYED_HEADER_TOML: &str = include_str!("fixtures/keyed_header.aomi.toml");

const LLAMA_REPLY: &str = r#"{"coins":{"coingecko:ethereum":{"decimals":18,"symbol":"ETH","price":3000.5,"timestamp":1,"confidence":0.99}}}"#;
const JUPITER_REPLY: &str =
    r#"{"So11111111111111111111111111111111111111112":{"usdPrice":150.25}}"#;
const MINT: &str = "So11111111111111111111111111111111111111112";

struct Secrets(Option<&'static str>);

#[async_trait::async_trait]
impl HostServices for Secrets {
    async fn secret(&self, _: &str, _: &str, _: SecretOwner, _: Option<&str>) -> Option<String> {
        self.0.map(str::to_owned)
    }

    async fn evm_read(&self, _: u64, _: &View, _: &str, _: &Value) -> Result<ReadReply, Error> {
        Err(Error::new(ErrorCode::ChainReadFailed, "unused"))
    }

    async fn svm_read(&self, _: &str, _: &str, _: &Value) -> Result<ReadReply, Error> {
        Err(Error::new(ErrorCode::ChainReadFailed, "unused"))
    }

    async fn simulate(&self, _: &SimRequest) -> Result<SimResult, Error> {
        Err(Error::new(ErrorCode::ChainReadFailed, "unused"))
    }
}

/// A sandbox whose `host` reaches a mock answering `body`, and the package loaded.
async fn load(
    wasm: &[u8],
    toml: &str,
    host: &'static str,
    body: &'static str,
) -> (Sandbox, PackageModule, Seen) {
    let (addr, seen) = mock(&[host], move |_| async move {
        reply("200 OK", "", body.as_bytes())
    })
    .await;
    let mut sandbox = Sandbox::new().unwrap();
    sandbox.resolve(host, addr);
    let config: PackageConfig = toml::from_str(toml).unwrap();
    let name = config.package.name.clone();
    let module = PackageModule::new(&sandbox, wasm, config, name)
        .await
        .unwrap();
    (sandbox, module, seen)
}

async fn price(
    sandbox: &Sandbox,
    module: &PackageModule,
    args: Value,
    secret: Option<&'static str>,
) -> CallOutput {
    let ctx = CallContext {
        call_id: "call-1".into(),
        thread_id: "thread-1".into(),
        account_id: Some("account-1".into()),
        agent_id: "aomi/main".into(),
        wallets: Vec::new(),
        chains: vec![Chain::Evm(1)],
        public: false,
        continuation: None,
    };
    let services = Arc::new(Secrets(secret));
    sandbox
        .call(module, "price", &args.to_string(), ctx, services)
        .await
        .unwrap()
}

fn data(output: &CallOutput) -> Value {
    match &output.result {
        Ok(Outcome::Data(reply)) => serde_json::from_str(&reply.value).unwrap(),
        other => panic!("expected data, got {other:?}"),
    }
}

fn tool_names(module: &PackageModule) -> Vec<&str> {
    let tools = &module.manifest().tools;
    tools.iter().map(|tool| tool.name.as_str()).collect()
}

#[tokio::test]
async fn hello_reader_answers() {
    let (sandbox, module, seen) = load(
        HELLO_READER,
        HELLO_READER_TOML,
        "coins.llama.fi",
        LLAMA_REPLY,
    )
    .await;
    assert_eq!(tool_names(&module), ["price"]);

    let output = price(
        &sandbox,
        &module,
        json!({ "coins": ["coingecko:ethereum"] }),
        None,
    )
    .await;
    let coin = &data(&output)["coins"]["coingecko:ethereum"];
    assert_eq!(
        *coin,
        json!({ "symbol": "ETH", "price": 3000.5, "confidence": 0.99 })
    );

    assert_eq!(output.records.len(), 1);
    assert_eq!(output.records[0].host, "coins.llama.fi");
    assert_eq!(output.records[0].status, 200);
    let paths: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|(p, _)| p.clone())
        .collect();
    assert_eq!(paths, ["/prices/current/coingecko:ethereum"]);
}

#[tokio::test]
async fn keyed_header_injects_key() {
    let (sandbox, module, seen) =
        load(KEYED_HEADER, KEYED_HEADER_TOML, "api.jup.ag", JUPITER_REPLY).await;
    assert_eq!(tool_names(&module), ["price"]);

    let output = price(
        &sandbox,
        &module,
        json!({ "ids": [MINT] }),
        Some("dummy-key-123"),
    )
    .await;
    let reply = data(&output);
    assert_eq!(reply["record"], 0);
    assert_eq!(reply["prices"][MINT]["usdPrice"], 150.25);
    assert!(!reply.to_string().contains("dummy-key-123"));

    assert_eq!(output.records.len(), 1);
    assert_eq!(output.records[0].host, "api.jup.ag");
    assert_eq!(output.records[0].status, 200);
    assert!(!output.records[0].path.contains("dummy-key-123"));

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].1["x-api-key"], "dummy-key-123");
}

#[tokio::test]
async fn keyed_header_without_key() {
    let (sandbox, module, seen) =
        load(KEYED_HEADER, KEYED_HEADER_TOML, "api.jup.ag", JUPITER_REPLY).await;

    let output = price(&sandbox, &module, json!({ "ids": [MINT] }), None).await;
    let error = output.result.unwrap_err();
    assert_eq!(error.code, "secret_missing");
    assert!(error.message.contains("JUPITER_API_KEY"));
    assert!(output.records.is_empty());
    assert!(seen.lock().unwrap().is_empty());
}
