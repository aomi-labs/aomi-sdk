//! `permissions.readers`: a reader sends only the requests its package lists,
//! for the wallet the host reads for, and what it reports of the venue comes
//! back typed with the replies it came from.

mod common;

use std::sync::Arc;

use aomi_sandbox::{
    Chain, Error, ErrorCode, HostServices, Item, PackageConfig, PackageModule, ReadContext,
    ReadError, ReadOutput, ReadReply, Sandbox, SecretOwner, Side, SimRequest, SimResult, View,
};
use common::{Seen, mock, reply};
use serde_json::{Value, json};

const VENUE: &[u8] = include_bytes!("fixtures/venue_reader.wasm");
const HOST: &str = "api.venue.test";
const WALLET: &str = "0xAbC0000000000000000000000000000000000001";
const GRANTS: &str = "
  readers:
    accounts:
      - host: api.venue.test
        method: POST
        path: /info
        body: { type: [accountState], user: account }
        as_of: { ms: /time }
      - { host: api.venue.test, method: GET, path: \"/u/{account}\", query: { env: [main] } }
";
const STATE: &str = r#"{"time": 1766000000123, "equity": "-12.500000000000000001", "available": "0",
    "positions": [{"symbol": "BTC", "size": "-0.015", "entry": "98000.5", "pnl": "-3.25"}]}"#;

struct Nothing;

#[async_trait::async_trait]
impl HostServices for Nothing {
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

struct Venue {
    sandbox: Sandbox,
    module: PackageModule,
    seen: Seen,
}

impl Venue {
    async fn new(grants: &str, status: &'static str, body: &'static str) -> Self {
        let (addr, seen) = mock(&[HOST], move |_| async move {
            reply(status, "location: /else\r\n", body.as_bytes())
        })
        .await;
        let mut sandbox = Sandbox::local_only().unwrap();
        sandbox.resolve(HOST, addr);
        let module = Self::load(&sandbox, grants).await.unwrap();
        Self {
            sandbox,
            module,
            seen,
        }
    }

    async fn load(sandbox: &Sandbox, grants: &str) -> Result<PackageModule, Error> {
        let yaml = format!("package: {{ name: venue }}\npermissions:\n  http: [{HOST}]{grants}");
        let config = PackageConfig::from_aomi_yaml(&yaml).unwrap();
        PackageModule::new(sandbox, VENUE, config, "venue".into()).await
    }

    fn at() -> ReadContext {
        ReadContext {
            chain: Chain::Evm(1),
            block: None,
        }
    }

    async fn read(&self, items: &[Item]) -> ReadOutput<Vec<aomi_sandbox::Position>> {
        self.sandbox
            .read(
                &self.module,
                "accounts",
                items,
                WALLET,
                Self::at(),
                Arc::new(Nothing),
            )
            .await
    }

    async fn send(&self, request: Value) -> ReadOutput<Vec<aomi_sandbox::Position>> {
        self.read(&[Item::Market(request.to_string())]).await
    }
}

fn code<T>(output: &ReadOutput<T>) -> ErrorCode {
    match &output.result {
        Err(ReadError::Host(error)) => error.code,
        Err(ReadError::Package(error)) => panic!("the package failed: {error:?}"),
        Ok(_) => panic!("the read succeeded"),
    }
}

#[tokio::test]
async fn a_granted_read_returns_typed_facts_and_its_reply() {
    let venue = Venue::new(GRANTS, "200 OK", STATE).await;
    let items = venue
        .sandbox
        .discover(
            &venue.module,
            "accounts",
            WALLET,
            Venue::at(),
            Arc::new(Nothing),
        )
        .await
        .result
        .unwrap();
    let output = venue.read(&items).await;
    assert!(output.result.unwrap().is_empty(), "no on-chain position");
    let [account] = output.venue.accounts.as_slice() else {
        panic!("{:?}", output.venue);
    };
    assert_eq!(account.equity, "-12.500000000000000001");
    assert_eq!(account.currency, "USDC");
    let [held] = output.venue.holdings.as_slice() else {
        panic!("{:?}", output.venue);
    };
    assert_eq!(
        (held.instrument.symbol.as_str(), held.size.as_str()),
        ("BTC", "0.015")
    );
    assert_eq!(held.side, Side::Short);
    let [record] = output.http.as_slice() else {
        panic!("{:?}", output.http);
    };
    assert_eq!(
        (record.host.as_str(), record.path.as_str(), record.status),
        (HOST, "/info", 200)
    );
    assert_eq!(record.venue_time_ms, Some(1_766_000_000_123));
    let seen = venue.seen.lock().unwrap();
    assert!(!seen[0].1.contains_key("x-smuggled"), "{:?}", seen[0].1);
    assert_eq!(seen[0].1["content-type"], "application/json");
}

#[tokio::test]
async fn a_request_outside_the_grants_is_never_sent() {
    let venue = Venue::new(GRANTS, "200 OK", STATE).await;
    let info = format!("https://{HOST}/info");
    let state = |user: &str| json!({"type": "accountState", "user": user});
    let own = state(WALLET);
    for request in [
        json!({"method": "POST", "url": info, "body": {"type": "order", "user": WALLET}}),
        json!({"method": "POST", "url": info, "body": state("0x02")}),
        json!({"method": "POST", "url": info, "body": {"type": "accountState", "user": WALLET, "action": 1}}),
        json!({"method": "POST", "url": info,
            "body": format!(r#"{{"type":"accountState","type":"order","user":"{WALLET}"}}"#)}),
        json!({"method": "POST", "url": format!("{info}?x=1"), "body": own}),
        json!({"method": "POST", "url": format!("https://{HOST}/exchange"), "body": own}),
        json!({"method": "PUT", "url": info, "body": own}),
        json!({"method": "GET", "url": info}),
        json!({"method": "GET", "url": format!("https://{HOST}/u/0x02?env=main")}),
        json!({"method": "GET", "url": format!("https://{HOST}/u/{WALLET}?env=staging")}),
    ] {
        let output = venue.send(request.clone()).await;
        assert_eq!(code(&output), ErrorCode::HttpNotGranted, "{request}");
        assert!(output.http.is_empty() && output.venue.is_empty());
    }
    let elsewhere = json!({"method": "GET", "url": "https://evil.test/"});
    assert_eq!(
        code(&venue.send(elsewhere).await),
        ErrorCode::HttpHostNotAllowed
    );
    let long = json!({"method": "POST", "url": info, "body": "x".repeat(70_000)});
    assert_eq!(code(&venue.send(long).await), ErrorCode::HttpLimit);
    // `confirm` reads for no account.
    let confirmed = venue
        .sandbox
        .confirm(
            &venue.module,
            "accounts",
            "0x1",
            Venue::at(),
            Arc::new(Nothing),
        )
        .await;
    assert_eq!(code(&confirmed), ErrorCode::HttpNotGranted);
    assert!(venue.seen.lock().unwrap().is_empty());
    let get = json!({"method": "GET", "url": format!("https://{HOST}/u/{WALLET}?env=main")});
    assert!(venue.send(get).await.result.is_ok());
}

#[tokio::test]
async fn a_redirect_or_a_bad_amount_reports_nothing() {
    let own = json!({"method": "POST", "url": format!("https://{HOST}/info"),
        "body": {"type": "accountState", "user": WALLET}});
    let venue = Venue::new(GRANTS, "307 Temporary Redirect", STATE).await;
    let output = venue.send(own.clone()).await;
    assert_eq!(code(&output), ErrorCode::HttpRedirectRefused);
    assert_eq!(output.http[0].status, 307);
    let venue = Venue::new(GRANTS, "200 OK", r#"{"equity": "1e9"}"#).await;
    let output = venue.send(own.clone()).await;
    assert!(matches!(&output.result, Err(ReadError::Package(e)) if e.code == "invalid_venue_fact"));
    assert!(output.venue.is_empty());
    let venue = Venue::new(GRANTS, "503 Service Unavailable", "{}").await;
    let output = venue.send(own.clone()).await;
    assert!(matches!(&output.result, Err(ReadError::Package(e)) if e.code == "venue_unavailable"));
    assert_eq!(output.http[0].status, 503);
    assert!(!output.unanswered);
    // Nothing listens: the host is a source that did not answer.
    let mut venue = Venue::new(GRANTS, "200 OK", STATE).await;
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = closed.local_addr().unwrap();
    drop(closed);
    venue.sandbox.resolve(HOST, addr);
    let output = venue.send(own).await;
    assert!(matches!(&output.result, Err(ReadError::Package(_))));
    assert!(output.unanswered && output.http.is_empty());
}

#[tokio::test]
async fn a_list_covers_every_reader_and_names_only_exported_ones() {
    let own = json!({"method": "POST", "url": format!("https://{HOST}/info"),
        "body": {"type": "accountState", "user": WALLET}});
    let venue = Venue::new("\n  readers: { accounts: [] }\n", "200 OK", STATE).await;
    assert!(venue.module.config().scoped_readers());
    assert_eq!(
        code(&venue.send(own.clone()).await),
        ErrorCode::HttpNotGranted
    );
    // Without a list a reader keeps every listed host.
    let venue = Venue::new("\n", "200 OK", STATE).await;
    assert!(!venue.module.config().scoped_readers());
    assert!(venue.send(own).await.result.is_ok());
    let sandbox = Sandbox::local_only().unwrap();
    let error = Venue::load(&sandbox, "\n  readers: { other: [] }\n")
        .await
        .err()
        .unwrap();
    assert!(error.message.contains("does not export"), "{error}");
    let other = GRANTS.replace("host: api.venue.test\n", "host: evil.test\n");
    let error = Venue::load(&sandbox, &other).await.err().unwrap();
    assert!(error.message.contains("evil.test"), "{error}");
}
