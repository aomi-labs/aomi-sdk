//! P1: the SDK's two example packages, built from aomi-sdk, run in the host.

mod common;

use std::sync::Arc;

use aomi_sandbox::{
    CallContext, CallOutput, Chain, Outcome, PackageConfig, PackageModule, Sandbox,
};
use common::{Secrets, Seen, mock, reply};
use serde_json::{Value, json};

const HELLO_READER: &[u8] = include_bytes!("fixtures/hello_reader.wasm");
const HELLO_READER_YAML: &str = include_str!("fixtures/hello_reader.aomi.yaml");
const KEYED_HEADER: &[u8] = include_bytes!("fixtures/keyed_header.wasm");
const KEYED_HEADER_YAML: &str = include_str!("fixtures/keyed_header.aomi.yaml");

const LLAMA_REPLY: &str = r#"{"coins":{"coingecko:ethereum":{"decimals":18,"symbol":"ETH","price":3000.5,"timestamp":1,"confidence":0.99}}}"#;
const JUPITER_REPLY: &str =
    r#"{"So11111111111111111111111111111111111111112":{"usdPrice":150.25}}"#;
const MINT: &str = "So11111111111111111111111111111111111111112";

/// A sandbox whose `host` reaches a mock answering `body`, and the package loaded.
async fn load(
    wasm: &[u8],
    manifest: &str,
    host: &'static str,
    body: &'static str,
) -> (Sandbox, PackageModule, Seen) {
    let (addr, seen) = mock(&[host], move |_| async move {
        reply("200 OK", "", body.as_bytes())
    })
    .await;
    let mut sandbox = Sandbox::new().unwrap();
    sandbox.resolve(host, addr);
    let config = PackageConfig::from_aomi_yaml(manifest).unwrap();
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
        HELLO_READER_YAML,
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
        load(KEYED_HEADER, KEYED_HEADER_YAML, "api.jup.ag", JUPITER_REPLY).await;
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
        load(KEYED_HEADER, KEYED_HEADER_YAML, "api.jup.ag", JUPITER_REPLY).await;

    let output = price(&sandbox, &module, json!({ "ids": [MINT] }), None).await;
    let error = output.result.unwrap_err();
    assert_eq!(error.code, "secret_missing");
    assert!(error.message.contains("JUPITER_API_KEY"));
    assert!(output.records.is_empty());
    assert!(seen.lock().unwrap().is_empty());
}

/// A10: a reader built with aomi-sdk's `svm` feature alone
/// (tests/guests/svm-reader) confirms and reads account items in the host.
#[tokio::test]
async fn an_svm_only_reader_reads_account_items() {
    const SVM_READER: &[u8] = include_bytes!("fixtures/svm_reader.wasm");
    let sandbox = Sandbox::new().unwrap();
    let config: PackageConfig = toml::from_str("[package]\nname = \"svm-reader\"\n").unwrap();
    let module = PackageModule::new(&sandbox, SVM_READER, config, "svm-reader".into())
        .await
        .unwrap();
    assert_eq!(module.manifest().readers[0].name, "stakes");
    let at = || aomi_sandbox::ReadContext {
        chain: Chain::Svm("mainnet-beta".into()),
        block: None,
    };
    let services = || Arc::new(Secrets(None));
    let account = "Stake11111111111111111111111111111111111111";
    let confirmed = sandbox
        .confirm(&module, "stakes", account, at(), services())
        .await;
    assert!(confirmed.result.unwrap());
    let wallet = "9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM";
    let item = aomi_sandbox::Item::Account(account.into());
    let read = sandbox
        .read(&module, "stakes", &[item], wallet, at(), services())
        .await;
    let positions = read.result.unwrap();
    assert_eq!(positions.len(), 1);
    let p = &positions[0];
    assert_eq!(
        (
            p.contract.as_str(),
            p.id.as_deref(),
            p.legs[0].amount.as_str()
        ),
        (account, Some(wallet), "1000000000")
    );
    assert!(matches!(p.kind, aomi_sandbox::PositionKind::Staked));
}

/// A perp names its market beside the position, and a refused amount fails the read.
#[tokio::test]
async fn a_perp_position_carries_its_holding() {
    const SVM_READER: &[u8] = include_bytes!("fixtures/svm_reader.wasm");
    let sandbox = Sandbox::new().unwrap();
    let config: PackageConfig = toml::from_str("[package]\nname = \"svm-reader\"\n").unwrap();
    let module = PackageModule::new(&sandbox, SVM_READER, config, "svm-reader".into())
        .await
        .unwrap();
    let wallet = "9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM";
    let read = async |accounts: &[&str]| {
        let items: Vec<_> = (accounts.iter())
            .map(|a| aomi_sandbox::Item::Account(a.to_string()))
            .collect();
        let at = aomi_sandbox::ReadContext {
            chain: Chain::Svm("mainnet-beta".into()),
            block: None,
        };
        sandbox
            .read(
                &module,
                "stakes",
                &items,
                wallet,
                at,
                Arc::new(Secrets(None)),
            )
            .await
    };
    let output = read(&["Stake1", "Perp0.25"]).await;
    assert_eq!(output.result.unwrap().len(), 2);
    assert!(output.venue.is_empty() && output.perps.len() == 1);
    let held = &output.perps[&("Perp0.25".to_owned(), wallet.to_owned())];
    assert_eq!(
        (held.instrument.symbol.as_str(), held.size.as_str()),
        ("SOL", "0.25")
    );
    let output = read(&["Perp1e9"]).await;
    assert!(
        matches!(&output.result, Err(aomi_sandbox::ReadError::Package(e)) if e.code == "invalid_venue_fact")
    );
    assert!(output.perps.is_empty());
}

/// A reader states more about its positions, and answers what the host asks
/// for: a share's worth alone, whatever the wallet holds.
#[tokio::test]
async fn a_reader_states_facts_at_the_depth_asked_for() {
    use aomi_sandbox::{
        Depth, Error, Fact, HostServices, ReadReply, SecretOwner, SimRequest, SimResult, View,
    };
    struct At(Depth);
    #[async_trait::async_trait]
    impl HostServices for At {
        fn depth(&self) -> Depth {
            self.0
        }
        async fn secret(
            &self,
            _: &str,
            _: &str,
            _: SecretOwner,
            _: Option<&str>,
        ) -> Option<String> {
            None
        }
        async fn evm_read(&self, _: u64, _: &View, _: &str, _: &Value) -> Result<ReadReply, Error> {
            unreachable!()
        }
        async fn svm_read(&self, _: &str, _: &str, _: &Value) -> Result<ReadReply, Error> {
            unreachable!()
        }
        async fn simulate(&self, _: &SimRequest) -> Result<SimResult, Error> {
            unreachable!()
        }
    }
    const SVM_READER: &[u8] = include_bytes!("fixtures/svm_reader.wasm");
    let sandbox = Sandbox::new().unwrap();
    let config: PackageConfig = toml::from_str("[package]\nname = \"svm-reader\"\n").unwrap();
    let module = PackageModule::new(&sandbox, SVM_READER, config, "svm-reader".into())
        .await
        .unwrap();
    let wallet = "9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM";
    let read = async |account: &str, depth: Depth| {
        let at = aomi_sandbox::ReadContext {
            chain: Chain::Svm("mainnet-beta".into()),
            block: None,
        };
        let items = [aomi_sandbox::Item::Account(account.into())];
        let services = Arc::new(At(depth));
        sandbox
            .read(&module, "stakes", &items, wallet, at, services)
            .await
    };
    let output = read("Stake7", Depth::Position).await;
    assert_eq!(output.result.unwrap().len(), 1);
    let [said] = output.facts.as_slice() else {
        panic!("{:?}", output.facts);
    };
    assert_eq!(
        (said.contract.as_str(), said.id.as_deref()),
        ("Stake7", Some(wallet))
    );
    assert!(matches!(said.fact, Fact::Asked(1_766_000_000)));
    let output = read("Stake7", Depth::Share).await;
    assert!(output.result.unwrap().is_empty());
    assert!(matches!(&output.facts[0].fact, Fact::Share(worth) if worth == "7"));
    // A number that is not one fails the read and leaves nothing behind.
    let output = read("Perp1", Depth::Share).await;
    assert!(output.result.is_err() && output.facts.is_empty());
}

/// A9: an API-only position: no inventory candidate, the reader's
/// `discover` names the item, and `read` reads it.
#[tokio::test]
async fn discover_finds_what_no_inventory_lists() {
    const SVM_READER: &[u8] = include_bytes!("fixtures/svm_reader.wasm");
    let sandbox = Sandbox::new().unwrap();
    let config: PackageConfig = toml::from_str("[package]\nname = \"svm-reader\"\n").unwrap();
    let module = PackageModule::new(&sandbox, SVM_READER, config, "svm-reader".into())
        .await
        .unwrap();
    let at = || aomi_sandbox::ReadContext {
        chain: Chain::Svm("mainnet-beta".into()),
        block: None,
    };
    let wallet = "9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM";
    let found = sandbox
        .discover(&module, "stakes", wallet, at(), Arc::new(Secrets(None)))
        .await
        .result
        .unwrap();
    let [aomi_sandbox::Item::Account(account)] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert_eq!(account, "Stake9WzDXwBb");
    let read = sandbox
        .read(
            &module,
            "stakes",
            &found,
            wallet,
            at(),
            Arc::new(Secrets(None)),
        )
        .await;
    assert_eq!(read.result.unwrap()[0].contract, *account);
    let unknown = sandbox
        .discover(&module, "nope", wallet, at(), Arc::new(Secrets(None)))
        .await;
    assert!(
        matches!(unknown.result, Err(aomi_sandbox::ReadError::Package(e)) if e.code == "unknown_reader")
    );
}
