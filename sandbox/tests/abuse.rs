//! T1 + T2: the abuse fixture (tests/guests/abuse) against the sandbox's limits.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use aomi_sandbox::{
    CallContext, CallOutput, Chain, Error, ErrorCode, HostServices, Outcome, PackageConfig,
    PackageModule, ReadReply, Sandbox, SecretOwner, SimRequest, SimResult, View,
};
use common::{Seen, mock, reply};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};

const ABUSE: &[u8] = include_bytes!("fixtures/abuse.wasm");
const CONTRACT2: &[u8] = include_bytes!("fixtures/abuse-contract2.wasm");
const BAD_MANIFEST: &[u8] = include_bytes!("fixtures/abuse-bad-manifest.wasm");

const HOSTS: &str = r#"
[package]
name = "abuse"

[network]
hosts = ["api.one.test", "api.two.test"]
"#;

async fn module(sandbox: &Sandbox, config: &str) -> PackageModule {
    paced(sandbox, config, "abuse").await
}

async fn paced(sandbox: &Sandbox, config: &str, pace_key: &str) -> PackageModule {
    static PRECOMPILED: OnceLock<Vec<u8>> = OnceLock::new();
    let precompiled =
        PRECOMPILED.get_or_init(|| Sandbox::new().unwrap().precompile(ABUSE).unwrap());
    let config: PackageConfig = toml::from_str(config).unwrap();
    // SAFETY: the bytes come from `Sandbox::precompile` in this process.
    unsafe {
        PackageModule::precompiled(
            sandbox,
            "abuse".into(),
            precompiled,
            config,
            pace_key.into(),
        )
    }
    .await
    .unwrap()
}

fn ctx() -> CallContext {
    CallContext {
        call_id: "call-1".into(),
        thread_id: "thread-1".into(),
        account_id: Some("account-1".into()),
        agent_id: "aomi/main".into(),
        wallets: Vec::new(),
        chains: vec![Chain::Evm(1)],
        public: false,
        continuation: None,
    }
}

struct Services(HashMap<&'static str, &'static str>);

#[async_trait::async_trait]
impl HostServices for Services {
    async fn secret(&self, _: &str, slot: &str, _: SecretOwner, _: Option<&str>) -> Option<String> {
        self.0.get(slot).map(|value| value.to_string())
    }

    /// A receipt read is refused the way the backend refuses a view the method
    /// cannot serve; every other read answers `0x1`.
    async fn evm_read(
        &self,
        _: u64,
        _: &View,
        method: &str,
        _: &Value,
    ) -> Result<ReadReply, Error> {
        if method == "eth_getTransactionReceipt" {
            return Err(Error::new(ErrorCode::ViewUnsupported, "pinned receipt"));
        }
        Ok(ReadReply {
            result: "\"0x1\"".into(),
            at: Some(1),
        })
    }

    async fn svm_read(&self, _: &str, _: &str, _: &Value) -> Result<ReadReply, Error> {
        Err(Error::new(ErrorCode::ChainReadFailed, "unused"))
    }

    async fn simulate(&self, _: &SimRequest) -> Result<SimResult, Error> {
        Err(Error::new(ErrorCode::ChainReadFailed, "unused"))
    }
}

/// Also proves the call future is `Send`, so the backend can spawn it.
fn send<F: Future + Send>(future: F) -> F {
    future
}

async fn call(
    sandbox: &Sandbox,
    module: &PackageModule,
    tool: &str,
    args: Value,
    secrets: &[(&'static str, &'static str)],
) -> Result<CallOutput, Error> {
    let services = Arc::new(Services(secrets.iter().copied().collect()));
    send(sandbox.call(module, tool, &args.to_string(), ctx(), services)).await
}

fn data(output: CallOutput) -> Value {
    match output.result {
        Ok(Outcome::Data(reply)) => serde_json::from_str(&reply.value).unwrap(),
        other => panic!("expected data, got {other:?}"),
    }
}

/// A sandbox whose two test hosts reach a mock. `/redirect` answers 302; `/big`
/// waits until two such requests are in flight, then sends 5 MiB; everything
/// else answers 200 with its path.
async fn mocked() -> (Sandbox, Seen) {
    let both = Arc::new(tokio::sync::Barrier::new(2));
    let (addr, seen) = mock(&["api.one.test", "api.two.test"], move |path| {
        let both = both.clone();
        async move {
            let body = json!({ "path": path }).to_string();
            if path.starts_with("/redirect") {
                let location = "location: https://api.one.test/target\r\naomi-record: 99\r\n";
                reply("302 Found", location, body.as_bytes())
            } else if path == "/big" {
                both.wait().await;
                reply("200 OK", "", &vec![b'a'; 5 << 20])
            } else {
                reply("200 OK", "aomi-record: 99\r\n", body.as_bytes())
            }
        }
    })
    .await;
    let mut sandbox = Sandbox::new().unwrap();
    sandbox.resolve("api.one.test", addr);
    sandbox.resolve("api.two.test", addr);
    (sandbox, seen)
}

fn code(result: Result<CallOutput, Error>) -> ErrorCode {
    match result {
        Err(error) => error.code,
        Ok(output) => panic!("expected a host error, got {:?}", output.result),
    }
}

#[tokio::test]
async fn loop_times_out_within_the_deadline() {
    let sandbox = Sandbox::new().unwrap();
    let module = module(&sandbox, &format!("{HOSTS}\n[limits]\ntimeout_s = 1\n")).await;
    let start = Instant::now();
    let result = call(&sandbox, &module, "loop", Value::Null, &[]).await;
    let elapsed = start.elapsed();
    assert_eq!(code(result), ErrorCode::PackageTimeout);
    assert!(elapsed < Duration::from_millis(1050), "{elapsed:?}");
}

#[tokio::test]
async fn memory_bomb_hits_the_cap() {
    let sandbox = Sandbox::new().unwrap();
    let module = module(&sandbox, HOSTS).await;
    let result = call(&sandbox, &module, "memory", Value::Null, &[]).await;
    assert_eq!(code(result), ErrorCode::PackageMemory);
}

#[tokio::test]
async fn big_output_is_refused() {
    let sandbox = Sandbox::new().unwrap();
    let module = module(&sandbox, HOSTS).await;
    let result = call(&sandbox, &module, "big", Value::Null, &[]).await;
    assert_eq!(code(result), ErrorCode::ResultTooLarge);
}

#[tokio::test]
async fn big_failure_rule_is_refused() {
    let sandbox = Sandbox::new().unwrap();
    let module = module(&sandbox, HOSTS).await;
    let result = call(&sandbox, &module, "prepared_big", Value::Null, &[]).await;
    assert_eq!(code(result), ErrorCode::ResultTooLarge);
}

#[tokio::test]
async fn concurrent_replies_share_the_reply_cap() {
    let (sandbox, _) = mocked().await;
    let module = module(&sandbox, HOSTS).await;
    let args = json!({ "urls": ["https://api.one.test/big", "https://api.two.test/big"] });
    let result = call(&sandbox, &module, "get_all", args, &[]).await;
    assert_eq!(code(result), ErrorCode::HttpLimit);
}

#[tokio::test]
async fn unlisted_host_is_refused() {
    let sandbox = Sandbox::new().unwrap();
    let module = module(&sandbox, HOSTS).await;
    let args = json!({ "urls": ["https://evil.test/steal"] });
    let error = call(&sandbox, &module, "get", args, &[]).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::HttpHostNotAllowed);
    assert_eq!(
        error.to_string(),
        "[http_host_not_allowed] evil.test is not an allowed HTTPS host"
    );
}

#[tokio::test]
async fn redirect_is_recorded_and_refused() {
    let (sandbox, seen) = mocked().await;
    let module = module(&sandbox, HOSTS).await;
    let args = json!({ "urls": ["https://api.one.test/redirect"] });
    let result = call(&sandbox, &module, "get", args, &[]).await;
    assert_eq!(code(result), ErrorCode::HttpRedirectRefused);
    let paths: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|(p, _)| p.clone())
        .collect();
    assert_eq!(paths, ["/redirect"]);
}

#[tokio::test]
async fn header_slot_reaches_only_its_host() {
    let (sandbox, seen) = mocked().await;
    let config = format!(
        "{HOSTS}\n[[secrets]]\nname = \"API_KEY\"\nowner = \"builder\"\nhosts = [\"api.one.test\"]\nheader = \"x-api-key\"\nformat = \"Key {{}}\"\n"
    );
    let module = module(&sandbox, &config).await;
    let args = json!({ "urls": ["https://api.one.test/a?q=1", "https://api.two.test/b"] });
    let output = call(&sandbox, &module, "get", args, &[("API_KEY", "k-123")])
        .await
        .unwrap();
    let records: Vec<(u32, String, String, u16)> = output
        .records
        .iter()
        .map(|r| (r.seq, r.host.clone(), r.path.clone(), r.status))
        .collect();
    assert_eq!(
        records,
        [
            (0, "api.one.test".into(), "/a?q=1".into(), 200),
            (1, "api.two.test".into(), "/b".into(), 200)
        ]
    );
    let replies = data(output);
    assert_eq!(replies[0]["record"], "0");
    assert_eq!(replies[1]["record"], "1");
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen[0].1.get("x-api-key").map(String::as_str),
        Some("Key k-123")
    );
    assert_eq!(seen[1].1.get("x-api-key"), None);
}

#[tokio::test]
async fn hmac_matches_an_independent_mac() {
    let sandbox = Sandbox::new().unwrap();
    let config =
        format!("{HOSTS}\n[[secrets]]\nname = \"VENUE\"\nowner = \"builder\"\nhmac = true\n");
    let module = module(&sandbox, &config).await;
    let message = "recvWindow=5000&timestamp=1499827319559";
    let args = json!({ "slot": "VENUE", "message": message });
    let output = call(
        &sandbox,
        &module,
        "hmac",
        args,
        &[("VENUE", "venue-secret")],
    )
    .await
    .unwrap();
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(b"venue-secret").unwrap();
    mac.update(message.as_bytes());
    assert_eq!(
        data(output),
        json!(hex::encode(mac.finalize().into_bytes()))
    );
}

#[tokio::test]
async fn person_slot_is_not_revealable() {
    let sandbox = Sandbox::new().unwrap();
    let config = format!(
        "{HOSTS}\n[[secrets]]\nname = \"PERSON_KEY\"\nowner = \"person\"\nhosts = [\"api.one.test\"]\nheader = \"x-key\"\n"
    );
    let module = module(&sandbox, &config).await;
    let args = json!({ "slot": "PERSON_KEY" });
    let result = call(&sandbox, &module, "reveal", args, &[("PERSON_KEY", "mine")]).await;
    assert_eq!(code(result), ErrorCode::SecretNotRevealable);
}

#[tokio::test]
async fn second_request_inside_the_pace_is_refused() {
    let (sandbox, seen) = mocked().await;
    let config = format!("{HOSTS}\n[[network.pace]]\nhost = \"api.one.test\"\nrate = \"1/10s\"\n");
    let module = module(&sandbox, &config).await;
    let args = json!({ "urls": ["https://api.one.test/a", "https://api.one.test/b"] });
    let result = call(&sandbox, &module, "get", args, &[]).await;
    assert_eq!(code(result), ErrorCode::HttpPaced);
    assert_eq!(seen.lock().unwrap().len(), 1);
}

/// Two publishers' packages with one name pace apart: one spending its token
/// leaves the other's bucket full.
#[tokio::test]
async fn same_named_packages_of_two_publishers_pace_apart() {
    let (sandbox, seen) = mocked().await;
    let config = format!("{HOSTS}\n[[network.pace]]\nhost = \"api.one.test\"\nrate = \"1/10s\"\n");
    let one = paced(&sandbox, &config, "one/abuse").await;
    let two = paced(&sandbox, &config, "two/abuse").await;
    let get = || json!({ "urls": ["https://api.one.test/a"] });
    for module in [&one, &two] {
        let output = call(&sandbox, module, "get", get(), &[]).await.unwrap();
        assert_eq!(output.records.len(), 1, "{:?}", output.result);
    }
    let again = call(&sandbox, &one, "get", get(), &[]).await;
    assert_eq!(code(again), ErrorCode::HttpPaced);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn evm_write_method_is_refused() {
    let sandbox = Sandbox::new().unwrap();
    let module = module(&sandbox, HOSTS).await;
    let args = json!({ "method": "eth_sendRawTransaction" });
    let result = call(&sandbox, &module, "evm_read", args, &[]).await;
    assert_eq!(code(result), ErrorCode::ChainMethodNotAllowed);
}

/// A backend refusal keeps its code: it is not downgraded to `chain_read_failed`.
#[tokio::test]
async fn backend_view_refusal_reaches_the_package() {
    let sandbox = Sandbox::new().unwrap();
    let module = module(&sandbox, HOSTS).await;
    let args = json!({ "method": "eth_getTransactionReceipt" });
    let result = call(&sandbox, &module, "evm_read", args, &[]).await;
    assert_eq!(code(result), ErrorCode::ViewUnsupported);
}

#[tokio::test]
async fn trace_keeps_the_last_summary_bounded_and_redacted() {
    let sandbox = Sandbox::new().unwrap();
    let config = format!(
        "{HOSTS}\n[[secrets]]\nname = \"KEY\"\nowner = \"builder\"\nhosts = [\"api.one.test\"]\nreveal = true\n"
    );
    let module = module(&sandbox, &config).await;
    let secrets = [("KEY", "s3cret")];
    let args = json!({ "slot": "KEY" });
    let output = call(&sandbox, &module, "trace", args, &secrets).await;
    let output = output.unwrap();
    let trace = output.trace.clone().unwrap();
    assert_eq!(data(output), json!("traced"));
    assert_eq!(trace.glyph.unwrap().len(), aomi_sandbox::trace::TEXT_BYTES);
    assert_eq!(trace.tags.len(), aomi_sandbox::trace::TAGS);
    assert_eq!(trace.details.len(), aomi_sandbox::trace::DETAILS);
    assert_eq!(trace.details[0].value, "is [redacted]");

    let args = json!({ "slot": "KEY", "fail": true });
    let output = call(&sandbox, &module, "trace", args, &secrets).await;
    let output = output.unwrap();
    assert!(output.result.is_err());
    assert_eq!(output.trace, None);
}

/// An upstream that echoes an injected secret, copied into a detail, is redacted too.
#[tokio::test]
async fn trace_redacts_an_injected_secret() {
    let (sandbox, _) = mocked().await;
    let config = format!(
        "{HOSTS}\n[[secrets]]\nname = \"KEY\"\nowner = \"builder\"\nhosts = [\"api.one.test\"]\nquery = \"key\"\n"
    );
    let module = module(&sandbox, &config).await;
    let args = json!({ "url": "https://api.one.test/echo" });
    let output = call(&sandbox, &module, "trace", args, &[("KEY", "inj3cted")])
        .await
        .unwrap();
    let detail = &output.trace.unwrap().details[0];
    assert_eq!(detail.label, "echo");
    assert_eq!(detail.value, r#"{"path":"/echo?key=[redacted]"}"#);
}

#[tokio::test]
async fn wrong_contract_is_refused_at_load() {
    let sandbox = Sandbox::new().unwrap();
    let config: PackageConfig = toml::from_str(HOSTS).unwrap();
    let error = PackageModule::new(&sandbox, CONTRACT2, config, "abuse".into())
        .await
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::ContractMismatch);
    assert_eq!(error.message, "describe(): world 3; this host runs 2");
}

#[tokio::test]
async fn bad_manifest_is_refused_at_load() {
    let sandbox = Sandbox::new().unwrap();
    let config: PackageConfig = toml::from_str(HOSTS).unwrap();
    let error = PackageModule::new(&sandbox, BAD_MANIFEST, config, "abuse".into())
        .await
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        "[contract_mismatch] describe(): tool name \"bad-name\" is not [a-z0-9_]"
    );

    // `<package>_<tool>` over 64 bytes.
    let long = format!("[package]\nname = \"{}\"\n", "a".repeat(60));
    let config: PackageConfig = toml::from_str(&long).unwrap();
    let error = PackageModule::new(&sandbox, ABUSE, config, "a".repeat(60))
        .await
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::ContractMismatch);
    assert!(error.message.contains("over 64 bytes"), "{error}");
}

/// Records the view each EVM read is served at.
#[derive(Default)]
struct Views(std::sync::Mutex<Vec<String>>);

#[async_trait::async_trait]
impl HostServices for Views {
    async fn secret(&self, _: &str, _: &str, _: SecretOwner, _: Option<&str>) -> Option<String> {
        None
    }

    async fn evm_read(&self, _: u64, view: &View, _: &str, _: &Value) -> Result<ReadReply, Error> {
        self.0.lock().unwrap().push(format!("{view:?}"));
        Ok(ReadReply {
            result: "\"0x1\"".into(),
            at: None,
        })
    }

    async fn svm_read(&self, _: &str, _: &str, _: &Value) -> Result<ReadReply, Error> {
        Err(Error::new(ErrorCode::ChainReadFailed, "unused"))
    }

    async fn simulate(&self, _: &SimRequest) -> Result<SimResult, Error> {
        Err(Error::new(ErrorCode::ChainReadFailed, "unused"))
    }
}

/// A8: a reader pinned to a block is served there: a guest asking for
/// latest reads the pin, one asking for another block is refused, and the
/// host never reads anywhere else. Unpinned, the guest's view stands.
#[tokio::test]
async fn a_pinned_reader_reads_only_its_block() {
    let sandbox = Sandbox::new().unwrap();
    let module = module(&sandbox, HOSTS).await;
    let views = Arc::new(Views::default());
    let at = |block| aomi_sandbox::ReadContext {
        chain: Chain::Evm(1),
        block,
    };
    let read = |reader: &'static str, block| {
        let views = views.clone();
        let (sandbox, module) = (&sandbox, &module);
        async move {
            sandbox
                .read(
                    module,
                    reader,
                    &[],
                    "0x0000000000000000000000000000000000000001",
                    at(block),
                    views,
                )
                .await
        }
    };
    let pinned = read("latest", Some(123)).await;
    assert!(pinned.result.is_ok(), "{:?}", pinned.result);
    let other = read("block", Some(123)).await;
    match other.result {
        Err(aomi_sandbox::ReadError::Host(e)) => assert_eq!(e.code, ErrorCode::ViewUnsupported),
        other => panic!("{other:?}"),
    }
    assert!(read("latest", None).await.result.is_ok());
    assert_eq!(
        *views.0.lock().unwrap(),
        ["View::Block(123)", "View::Latest"]
    );
}
