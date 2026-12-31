//! The managed wallet belongs to a package's tools and its service handler. A
//! reader of the same package never reaches it, even when the host would answer,
//! and only the service can send a request.

mod common;

use std::sync::{Arc, Mutex};

use aomi_sandbox::{
    Binding, BindingStatus, CallContext, CallOutput, Chain, Error, ErrorCode, HostServices, Item,
    Outcome, PackageConfig, PackageModule, Purpose, ReadContext, ReadError, ReadOutput, ReadReply,
    Sandbox, SecretOwner, SimRequest, SimResult, View,
};
use common::{mock, reply};
use serde_json::Value;

const GUEST: &[u8] = include_bytes!("fixtures/wallet.wasm");
const HOST: &str = "api.venue.test";
const WALLET: &str = "
wallet:
  agent: true
  default: ask
  ask_only: false
  portfolio: true
  hosts: [api.venue.test]
  make_on: [connect]
  note: Signs an approved order
";
const GRANTS: &str = "
  readers:
    accounts:
      - { host: api.venue.test, method: GET, path: /positions }
";
const IMPORTS: [&str; 5] = ["lookup", "reserve", "prepare", "disconnect", "request"];

/// Answers every wallet import, so a refusal can only be the sandbox's own.
#[derive(Default)]
struct Willing(Mutex<Vec<String>>);

#[async_trait::async_trait]
impl HostServices for Willing {
    async fn service_request(&self, _: &str) -> Result<String, Error> {
        self.0.lock().unwrap().push("request".into());
        Ok("sent".into())
    }
    async fn managed_wallet(
        &self,
        reason: Purpose,
        _: &str,
        _: Option<String>,
        _: String,
    ) -> Result<Option<Binding>, Error> {
        self.0.lock().unwrap().push(format!("{reason:?}"));
        Ok(Some(Binding {
            id: "bound".into(),
            address: String::new(),
            public_key: String::new(),
            identifier: String::new(),
            attributes: "{}".into(),
            expires_at_ms: 0,
            status: BindingStatus::Active,
            sequence: 1,
        }))
    }
    async fn secret(&self, _: &str, _: &str, _: SecretOwner, _: Option<&str>) -> Option<String> {
        None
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

async fn load(sandbox: &Sandbox, wallet: &str, grants: &str) -> PackageModule {
    let yaml =
        format!("package: {{ name: exchange }}\npermissions:\n  http: [{HOST}]{grants}{wallet}");
    let config = PackageConfig::from_aomi_yaml(&yaml).unwrap();
    PackageModule::new(sandbox, GUEST, config, "exchange".into())
        .await
        .unwrap()
}

fn ctx() -> CallContext {
    CallContext {
        call_id: "call".into(),
        thread_id: "thread".into(),
        account_id: Some("account".into()),
        agent_id: "agent".into(),
        wallets: vec![],
        chains: vec![],
        public: false,
        continuation: None,
    }
}

fn data(output: Result<CallOutput, Error>) -> Value {
    match output.unwrap().result.unwrap() {
        Outcome::Data(reply) => serde_json::from_str(&reply.value).unwrap(),
        other => panic!("{other:?}"),
    }
}

fn denied<T: std::fmt::Debug>(output: ReadOutput<T>, what: &str) {
    match output.result {
        Err(ReadError::Host(error)) => {
            assert_eq!(error.code, ErrorCode::SignNotDeclared, "{what}")
        }
        other => panic!("{what}: {other:?}"),
    }
    assert!(output.http.is_empty() && output.venue.is_empty());
}

#[tokio::test]
async fn a_reader_never_reaches_the_managed_wallet() {
    let sandbox = Sandbox::local_only().unwrap();
    let at = || ReadContext {
        chain: Chain::Evm(1),
        block: None,
    };
    // With and without a list of reader requests.
    for grants in [GRANTS, "\n"] {
        let module = load(&sandbox, WALLET, grants).await;
        let host = Arc::new(Willing::default());
        for what in IMPORTS {
            let confirmed = sandbox.confirm(&module, "accounts", what, at(), host.clone());
            denied(confirmed.await, what);
            let found = sandbox.discover(&module, "accounts", what, at(), host.clone());
            denied(found.await, what);
            let items = [Item::Market(what.into())];
            let read = sandbox.read(&module, "accounts", &items, "0x1", at(), host.clone());
            denied(read.await, what);
        }
        assert!(host.0.lock().unwrap().is_empty(), "the host was asked");
    }
}

#[tokio::test]
async fn a_tool_sees_the_binding_but_cannot_send_or_run_the_service() {
    let sandbox = Sandbox::local_only().unwrap();
    let module = load(&sandbox, WALLET, GRANTS).await;
    assert!((module.manifest().tools.iter()).all(|tool| tool.name != "@service"));
    let host = Arc::new(Willing::default());
    let args = |what: &str| format!(r#"{{"try": "{what}"}}"#);
    let reserve = args("reserve");
    let bound = sandbox.call(&module, "connect", &reserve, ctx(), host.clone());
    assert_eq!(data(bound.await), "bound");
    for (tool, args) in [("connect", args("request")), ("@service", "request".into())] {
        let error = (sandbox
            .call(&module, tool, &args, ctx(), host.clone())
            .await)
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::SignNotDeclared, "{tool}");
    }
    assert_eq!(*host.0.lock().unwrap(), ["Purpose::Reserve"]);

    // Without a declared wallet nothing is served to anyone.
    let module = load(&sandbox, "\n", GRANTS).await;
    let host = Arc::new(Willing::default());
    for what in IMPORTS {
        let args = args(what);
        let call = sandbox.call(&module, "connect", &args, ctx(), host.clone());
        assert_eq!(call.await.unwrap_err().code, ErrorCode::SignNotDeclared);
    }
    for portfolio in [false, true] {
        let call = sandbox.service(&module, "request", ctx(), host.clone(), portfolio);
        assert_eq!(call.await.unwrap_err().code, ErrorCode::SignNotDeclared);
    }
    assert!(host.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_service_sends_through_the_host_and_fetches_only_for_a_portfolio() {
    let (addr, seen) = mock(&[HOST], |_| async { reply("200 OK", "", b"{}") }).await;
    let mut sandbox = Sandbox::local_only().unwrap();
    sandbox.resolve(HOST, addr);
    let module = load(&sandbox, WALLET, GRANTS).await;
    let host = Arc::new(Willing::default());
    let sent = sandbox.service(&module, "request", ctx(), host.clone(), false);
    assert_eq!(data(sent.await), "sent");
    let direct = sandbox.service(&module, "fetch", ctx(), host.clone(), false);
    assert_eq!(
        direct.await.unwrap_err().code,
        ErrorCode::HttpHostNotAllowed
    );
    assert!(seen.lock().unwrap().is_empty());
    let public = sandbox.service(&module, "fetch", ctx(), host, true);
    assert_eq!(data(public.await), true);
    assert_eq!(seen.lock().unwrap().len(), 1);
}
