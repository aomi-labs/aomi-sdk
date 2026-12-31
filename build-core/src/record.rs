//! `record`: one live tool call written as a fixture case. The component runs
//! in the same sandbox as `test`; the local upstream passes each request on to
//! the real host and each chain read goes to the RPC given for its chain. The
//! case is replayed before it is written, so a call that depends on the clock,
//! on chance, on a signature or on a part of a reply that a case does not keep
//! is refused rather than saved as a case that fails later or checks less.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aomi_sandbox::{
    Binding, Error, Family, HostServices, PackageConfig, Purpose, ReadReply, Sandbox,
    SecretEncoding, SecretOwner, SimRequest, SimResult, View,
};
use aomi_sdk::fixture::{
    self, AgentChain, EvmRead, Exchange, Expect, Fixture, Observed, Reply, Request, Seen, SvmRead,
};
use aomi_spec::{Bundle, CHAINS, LocalCatalogue};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use crate::fixtures::{Package, Upstream, fixture_view, managed_wallet, read_failed};
use crate::{Refusal, built_by, compile};

#[derive(clap::Args)]
pub struct Record {
    folder: PathBuf,
    /// The new case's name: it is written to `fixtures/<case>.json`.
    case: String,
    /// The short tool name.
    #[arg(long)]
    tool: String,
    /// The tool's arguments, as JSON.
    #[arg(long, default_value = "{}")]
    args: String,
    /// The built component; without it the package is built.
    #[arg(long)]
    wasm: Option<PathBuf>,
    #[arg(long)]
    evm_wallet: Option<String>,
    #[arg(long)]
    svm_wallet: Option<String>,
    /// Where to read a chain, `<chain>=<url>`; repeat for more. The chain is a
    /// name (`base`), an EVM chain id or a Solana cluster.
    #[arg(long, value_parser = rpc)]
    rpc: Vec<(AgentChain, String)>,
    /// A secret slot's value, `<slot>=<environment variable>`. The case holds
    /// a made-up value in its place.
    #[arg(long, value_parser = secret)]
    secret: Vec<(String, String)>,
}

/// The reply headers a case keeps. The rest say nothing about the answer or
/// may hold what must not be saved, such as a cookie or a new token. A tool
/// that reads another one fails the replay, so its case is written by hand.
const KEPT: [&str; 6] = [
    "content-type",
    "etag",
    "last-modified",
    "link",
    "location",
    "retry-after",
];

/// The headers that belong to one connection, and the one that asks for a
/// compressed reply, which a case cannot hold.
const CONNECTION: [&str; 5] = [
    "host",
    "connection",
    "content-length",
    "transfer-encoding",
    "accept-encoding",
];

fn rpc(text: &str) -> Result<(AgentChain, String), String> {
    let (name, url) = text
        .split_once('=')
        .ok_or("write it as <chain>=<url>".to_owned())?;
    let known = CHAINS.iter().find(|(chain, ..)| *chain == name);
    let id = name.parse().ok();
    let chain = match (id.or(known.and_then(|(_, _, id)| *id)), known) {
        (Some(id), _) => AgentChain::Evm(id),
        (_, Some((_, Family::Svm, _))) => AgentChain::Svm("mainnet-beta".into()),
        _ if ["mainnet-beta", "devnet", "testnet"].contains(&name) => AgentChain::Svm(name.into()),
        _ => return Err(format!("unknown chain {name}")),
    };
    Ok((chain, url.to_owned()))
}

fn secret(text: &str) -> Result<(String, String), String> {
    let (slot, variable) = text
        .split_once('=')
        .ok_or("write it as <slot>=<environment variable>".to_owned())?;
    let value = std::env::var(variable).map_err(|_| format!("{variable} is not set"))?;
    Ok((slot.to_owned(), value))
}

impl Record {
    pub async fn run(self) -> Result<Value, Refusal> {
        self.record(BTreeMap::new()).await
    }

    /// `origins` sends a host's requests elsewhere than `https://<host>`.
    async fn record(self, origins: BTreeMap<String, String>) -> Result<Value, Refusal> {
        let refused = |message: String| Refusal::new("record_failed", message);
        let named = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if self.case.is_empty() || !self.case.chars().all(named) {
            return Err(refused(
                "a case name has only letters, digits, - and _".into(),
            ));
        }
        let path = (self.folder.join("fixtures")).join(format!("{}.json", self.case));
        if path.exists() {
            return Err(refused(format!(
                "{} exists; delete it or pick another name",
                path.display()
            )));
        }
        let args = serde_json::from_str(&self.args)
            .map_err(|e| refused(format!("--args is not JSON: {e}")))?;
        let wasm = compile::component(&self.folder, self.wasm, false, false, false)?;
        let bundle = Bundle::pack(&self.folder, wasm.as_deref(), &LocalCatalogue, &built_by())?;
        let sandbox = Sandbox::local_only().map_err(|e| Refusal::new("sandbox", e.to_string()))?;
        let checked = bundle
            .check(&sandbox, "local", &aomi_spec::TokenRegistry::default())
            .await?;
        let package = Package::of(&sandbox, &bundle, &checked.release, checked.judges)?
            .ok_or_else(|| refused("a text-only package has no tools".into()))?;
        let config = &bundle.manifest().config;
        if let Some((slot, _)) = (self.secret.iter()).find(|(slot, _)| config.slot(slot).is_none())
        {
            return Err(refused(format!("{slot} is not one of the package's slots")));
        }

        let chains: Vec<_> = self.rpc.iter().map(|(chain, _)| chain.clone()).collect();
        let mut case = Fixture {
            schema: None,
            version: fixture::VERSION,
            tool: self.tool,
            args,
            secrets: self.secret.into_iter().collect(),
            svm_cluster: chains.iter().find_map(|chain| match chain {
                AgentChain::Svm(cluster) if self.svm_wallet.is_some() => Some(cluster.clone()),
                _ => None,
            }),
            svm_wallet: self.svm_wallet,
            evm_wallet: self.evm_wallet,
            evm_reads: vec![],
            svm_reads: vec![],
            simulations: vec![],
            continuation: None,
            unlisted: vec![],
            exchanges: vec![],
            expect: Expect::Data(Value::Null),
            trace: None,
        };
        let live = Arc::new(Live::new(self.rpc, case.secrets.clone(), origins)?);
        let (observed, _, trace) = package
            .call(&case, chains, Upstream::Live(live.clone()), live.clone())
            .await
            .map_err(refused)?;
        let seen = std::mem::take(&mut *live.seen.lock().unwrap());
        if let Some(problem) = seen.problem {
            return Err(refused(problem));
        }
        case.exchanges = seen.exchanges;
        let sent = seen.headers;
        case.evm_reads = seen.evm;
        case.svm_reads = seen.svm;
        case.trace = trace;
        case.expect = match observed {
            Observed::Data(v) => Expect::Data(v),
            Observed::Prepared(v) => Expect::Prepared(v),
            Observed::Sign(v) => Expect::Sign(v),
            Observed::Error { code, .. } => Expect::Error(code),
            Observed::Refused { code, message } => {
                let hint = match code.as_str() {
                    "chain_not_allowed" => "; give its RPC with --rpc <chain>=<url>",
                    _ => "",
                };
                return Err(refused(format!("[{code}] {message}{hint}")));
            }
        };
        let text = masked(&case, config).map_err(refused)?;
        let replay: Value = serde_json::from_str(&text).map_err(|e| refused(e.to_string()))?;
        let expect = replay["expect"].clone();

        // A second later, so that a clock in seconds shows too.
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let legs = package.run(replay).await.map_err(|e| {
            refused(format!(
                "the recorded case does not replay, so it was not saved: {e}"
            ))
        })?;
        if legs.iter().any(|leg| leg["result"] == "fail") {
            return Err(refused(format!(
                "a staged transaction fails the package's own rules: {}",
                json!(legs)
            )));
        }
        // A case names only the headers that carry a secret. Any other must
        // still be the same on each run, or the case would pass without it.
        for name in sent
            .iter()
            .flat_map(BTreeMap::keys)
            .collect::<BTreeSet<_>>()
        {
            let mut strict = case.clone();
            for (exchange, sent) in strict.exchanges.iter_mut().zip(&sent) {
                let headers = &mut exchange.request.headers;
                headers.insert(name.clone(), sent.get(name).cloned());
            }
            let strict = masked(&strict, config).map_err(refused)?;
            let strict = serde_json::from_str(&strict).map_err(|e| refused(e.to_string()))?;
            if package.run(strict).await.is_err() {
                return Err(refused(format!(
                    "the request header {name} changes with the time or the secret's value, so the case was not saved; write it by hand"
                )));
            }
        }

        let dir = self.folder.join("fixtures");
        std::fs::create_dir_all(&dir).map_err(|e| Refusal::io(&dir, e))?;
        std::fs::File::create_new(&path)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(|e| Refusal::io(&path, e))?;
        Ok(json!({
            "case": self.case,
            "file": path,
            "expect": expect,
            "exchanges": case.exchanges.len(),
            "chain_reads": case.evm_reads.len() + case.svm_reads.len(),
        }))
    }
}

/// The case as text, each secret value replaced by a made-up one wherever it
/// was sent or came back. Refused when a reply still spells one out in escapes.
fn masked(case: &Fixture, config: &PackageConfig) -> Result<String, String> {
    let mut text = serde_json::to_string_pretty(case).expect("a fixture is JSON") + "\n";
    let quoted = |text: &str| {
        let json = Value::from(text).to_string();
        json[1..json.len() - 1].to_owned()
    };
    let encoded = |text: &str| form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
    for (slot, value) in case.secrets.iter().filter(|(_, value)| !value.is_empty()) {
        let mut dummy = format!("test-{slot}");
        if config.slot(slot).map(|slot| slot.encoding) == Some(SecretEncoding::Base64) {
            dummy = STANDARD.encode(dummy);
        }
        text = text.replace(&quoted(value), &quoted(&dummy));
        text = text.replace(&encoded(value), &encoded(&dummy));
        let saved = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        if !dummy.contains(value) && spells(&saved, value) {
            return Err(format!(
                "a reply holds the value of {slot} in an escaped form, so the case was not saved"
            ));
        }
    }
    Ok(text)
}

/// Whether `secret` is in one of the value's strings, or in the JSON that a
/// string itself holds.
fn spells(value: &Value, secret: &str) -> bool {
    match value {
        Value::String(text) => {
            text.contains(secret)
                || serde_json::from_str(text).is_ok_and(|inner| spells(&inner, secret))
        }
        Value::Array(items) => items.iter().any(|item| spells(item, secret)),
        Value::Object(fields) => {
            (fields.iter()).any(|(name, item)| name.contains(secret) || spells(item, secret))
        }
        _ => false,
    }
}

/// The live services of one call, and all they answered.
pub(crate) struct Live {
    http: reqwest::Client,
    rpcs: Vec<(AgentChain, String)>,
    secrets: BTreeMap<String, String>,
    origins: BTreeMap<String, String>,
    seen: Mutex<Answers>,
}

#[derive(Default)]
struct Answers {
    exchanges: Vec<Exchange>,
    /// What each exchange's request sent in its headers.
    headers: Vec<BTreeMap<String, String>>,
    evm: Vec<EvmRead>,
    svm: Vec<SvmRead>,
    /// Why this call cannot become a case.
    problem: Option<String>,
}

impl Live {
    fn new(
        rpcs: Vec<(AgentChain, String)>,
        secrets: BTreeMap<String, String>,
        origins: BTreeMap<String, String>,
    ) -> Result<Self, Refusal> {
        // Already installed is fine.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| Refusal::new("record_failed", e.to_string()))?;
        Ok(Self {
            http,
            rpcs,
            secrets,
            origins,
            seen: Mutex::default(),
        })
    }

    fn problem(&self, message: String) -> Error {
        (self.seen.lock().unwrap().problem).get_or_insert(message.clone());
        read_failed(message)
    }

    /// Sends the package's request on; `None` when it cannot be recorded.
    pub(crate) async fn answer(&self, seen: &Seen) -> Option<Reply> {
        match self.exchange(seen).await {
            Ok((exchange, reply)) => {
                let mut answers = self.seen.lock().unwrap();
                answers.exchanges.push(exchange);
                let mut sent = seen.headers.clone();
                sent.retain(|name, _| !CONNECTION.contains(&name.as_str()));
                answers.headers.push(sent);
                Some(reply)
            }
            Err(message) => {
                self.problem(message);
                None
            }
        }
    }

    /// The exchange as a case keeps it, and the whole reply for the tool: one
    /// that reads what a case drops then fails the replay.
    async fn exchange(&self, seen: &Seen) -> Result<(Exchange, Reply), String> {
        let at = format!("{} {}{}", seen.method, seen.host, seen.path);
        let body = match seen.body.as_slice() {
            [] => None,
            sent => Some(serde_json::from_slice(sent).map_err(|_| {
                format!("{at} sends a body that is not JSON, which a case cannot hold")
            })?),
        };
        let origin = (self.origins.get(&seen.host).cloned())
            .unwrap_or_else(|| format!("https://{}", seen.host));
        let mut url = format!("{origin}{}", seen.path);
        if !seen.raw_query.is_empty() {
            url = format!("{url}?{}", seen.raw_query);
        }
        let method = seen.method.parse().map_err(|_| format!("{at}: method"))?;
        let mut request = self.http.request(method, url).body(seen.body.clone());
        for (name, value) in &seen.headers {
            if !CONNECTION.contains(&name.as_str()) {
                request = request.header(name, value);
            }
        }
        let lost = |e: reqwest::Error| format!("{at} got no answer: {}", e.without_url());
        let reply = request.send().await.map_err(lost)?;
        let status = reply.status().as_u16();
        let headers: BTreeMap<_, _> = (reply.headers().iter())
            .filter(|(name, _)| !CONNECTION.contains(&name.as_str()))
            .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
            .collect();
        let text = String::from_utf8(reply.bytes().await.map_err(lost)?.into())
            .map_err(|_| format!("{at} answered with bytes that are not text"))?;

        let query = seen.query();
        let pairs = seen.raw_query.split('&').filter(|p| !p.is_empty()).count();
        let whole = query.len() == pairs;
        let secret = |sent: &str| {
            self.secrets
                .values()
                .any(|v| !v.is_empty() && sent.contains(v))
        };
        let mut kept = headers.clone();
        kept.retain(|name, _| KEPT.contains(&name.as_str()));
        let whole_reply = Reply {
            status,
            headers,
            body: Value::String(text.clone()),
        };
        let exchange = Exchange {
            request: Request {
                method: seen.method.clone(),
                host: seen.host.clone(),
                path: seen.path.clone(),
                raw_query: (!whole).then(|| seen.raw_query.clone()),
                query: if whole { query } else { BTreeMap::new() },
                headers: (seen.headers.iter())
                    .filter(|(_, value)| secret(value))
                    .map(|(name, value)| (name.clone(), Some(value.clone())))
                    .collect(),
                body,
                any: vec![],
                signed_by: None,
                header_signed_by: None,
            },
            reply: Reply {
                status,
                headers: kept,
                body: readable(text),
            },
        };
        Ok((exchange, whole_reply))
    }

    /// One JSON-RPC call: its result, or the node's own error.
    async fn rpc(
        &self,
        chain: &AgentChain,
        method: &str,
        params: Value,
    ) -> Result<Result<Value, String>, Error> {
        let (_, url) = (self.rpcs.iter())
            .find(|(known, _)| known == chain)
            .expect("the call's chains are the ones with an RPC");
        let lost = |e: reqwest::Error| {
            self.problem(format!("{method}: the RPC failed: {}", e.without_url()))
        };
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let reply = self.http.post(url).json(&body).send().await;
        let reply: Value = (reply.and_then(|r| r.error_for_status()).map_err(lost)?)
            .json()
            .await
            .map_err(lost)?;
        match (reply.get("error"), reply.get("result")) {
            (Some(error), _) => {
                let message = error["message"].as_str().unwrap_or("unknown error");
                Ok(Err(message.to_owned()))
            }
            (None, Some(result)) => Ok(Ok(result.clone())),
            _ => Err(self.problem(format!("{method}: the RPC sent no result"))),
        }
    }
}

/// A JSON object or list as such, any other text as a string. So is JSON that
/// would come out with different digits or escapes.
fn readable(text: String) -> Value {
    let marks = |text: &str| {
        let mut marks: Vec<_> = text.chars().filter(|c| !c.is_whitespace()).collect();
        marks.sort_unstable();
        marks
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(value)
            if (value.is_object() || value.is_array())
                && marks(&value.to_string()) == marks(&text) =>
        {
            value
        }
        _ => Value::String(text),
    }
}

#[async_trait::async_trait]
impl HostServices for Live {
    async fn secret(&self, _: &str, slot: &str, _: SecretOwner, _: Option<&str>) -> Option<String> {
        self.secrets.get(slot).cloned()
    }

    async fn evm_read(
        &self,
        chain_id: u64,
        view: &View,
        method: &str,
        params: &Value,
    ) -> Result<ReadReply, Error> {
        let block = match view {
            View::Latest => None,
            View::Block(n) => Some(*n),
            View::Staged(_) => {
                return Err(self.problem("a read of staged state cannot be recorded".into()));
            }
        };
        let mut sent = params.clone();
        if let (
            Some(list),
            "eth_call" | "eth_getBalance" | "eth_getTransactionCount" | "eth_getCode",
        ) = (sent.as_array_mut(), method)
        {
            list.truncate(1);
            list.push(block.map_or("latest".into(), |n| format!("{n:#x}").into()));
        }
        let reply = self.rpc(&AgentChain::Evm(chain_id), method, sent).await?;
        self.seen.lock().unwrap().evm.push(EvmRead {
            chain_id,
            view: fixture_view(view),
            method: method.to_owned(),
            params: params.clone(),
            result: reply.clone().ok(),
            error: reply.clone().err(),
            at: block,
        });
        reply
            .map(|result| ReadReply {
                result: result.to_string(),
                at: block,
            })
            .map_err(read_failed)
    }

    async fn svm_read(
        &self,
        cluster: &str,
        method: &str,
        params: &Value,
    ) -> Result<ReadReply, Error> {
        let chain = AgentChain::Svm(cluster.to_owned());
        let reply = self.rpc(&chain, method, params.clone()).await?;
        let at = (reply.as_ref().ok()).and_then(|r| r.pointer("/context/slot")?.as_u64());
        self.seen.lock().unwrap().svm.push(SvmRead {
            cluster: cluster.to_owned(),
            method: method.to_owned(),
            params: params.clone(),
            result: reply.clone().ok(),
            error: reply.clone().err(),
            at,
        });
        reply
            .map(|result| ReadReply {
                result: result.to_string(),
                at,
            })
            .map_err(read_failed)
    }

    async fn managed_wallet(
        &self,
        reason: Purpose,
        _: &str,
        _: Option<String>,
        _: String,
    ) -> Result<Option<Binding>, Error> {
        managed_wallet(reason)
    }

    async fn simulate(&self, _: &SimRequest) -> Result<SimResult, Error> {
        Err(self.problem("a simulation runs on Aomi's host, so it cannot be recorded".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A local server that gives every request the same JSON answer; its origin.
    async fn server(headers: &'static str, body: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0; 8192];
                let _ = stream.read(&mut request).await.unwrap();
                let length = body.len();
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n{headers}content-length: {length}\r\nconnection: close\r\n\r\n{body}"
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        origin
    }

    /// An SDK example without its cases, and the call to record on it.
    fn example(name: &str, args: &str) -> (tempfile::TempDir, Record) {
        let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/.."));
        let dir = tempfile::tempdir().unwrap();
        for file in ["aomi.yaml", "icon.svg"] {
            let from = root.join("sdk/examples").join(name).join(file);
            std::fs::copy(from, dir.path().join(file)).unwrap();
        }
        let wasm = format!("{}.wasm", name.replace('-', "_"));
        let record = Record {
            folder: dir.path().into(),
            case: "live".into(),
            tool: "price".into(),
            args: args.into(),
            wasm: Some(root.join("sandbox/tests/fixtures").join(wasm)),
            evm_wallet: None,
            svm_wallet: None,
            rpc: vec![],
            secret: vec![],
        };
        (dir, record)
    }

    #[tokio::test]
    async fn a_recorded_call_replays_and_is_never_overwritten() {
        let origin = server(
            "set-cookie: session=1\r\n",
            r#"{ "coins": { "coingecko:ethereum": { "symbol": "ETH", "price": 3000.5, "confidence": 0.99 } } }"#,
        )
        .await;
        let origins = BTreeMap::from([("coins.llama.fi".to_owned(), origin)]);
        let args = r#"{"coins":["coingecko:ethereum"]}"#;
        let (dir, record) = example("hello-reader", args);
        let wasm = record.wasm.clone();
        let report = record.record(origins.clone()).await.unwrap();
        assert_eq!(report["exchanges"], 1);

        let file = dir.path().join("fixtures/live.json");
        let text = std::fs::read_to_string(&file).unwrap();
        let case = Fixture::parse(&text).unwrap();
        assert_eq!(
            case.exchanges[0].request.path,
            "/prices/current/coingecko:ethereum"
        );
        assert_eq!(
            case.exchanges[0].reply.headers.keys().collect::<Vec<_>>(),
            ["content-type"]
        );
        let tested = crate::fixtures::run(dir.path(), wasm.as_deref(), &[])
            .await
            .unwrap();
        assert_eq!(
            (&tested["passed"], &tested["failed"]),
            (&json!(1), &json!(0))
        );

        let (_, again) = example("hello-reader", args);
        let again = Record {
            folder: dir.path().into(),
            ..again
        };
        let refusal = again.record(origins).await.unwrap_err();
        assert!(refusal.message.contains("live.json exists"), "{refusal:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }

    #[tokio::test]
    async fn a_secret_is_replaced_wherever_it_shows() {
        let origin = server("", r#"{"mint":{"usdPrice":1.5,"note":"real/key+1"}}"#).await;
        let origins = BTreeMap::from([("api.jup.ag".to_owned(), origin)]);
        let (dir, mut record) = example("keyed-header", r#"{"ids":["mint"]}"#);
        record.secret = vec![("JUPITER_API_KEY".into(), "real/key+1".into())];
        let report = record.record(origins).await.unwrap();
        assert!(!report.to_string().contains("real"), "{report}");
        let text = std::fs::read_to_string(dir.path().join("fixtures/live.json")).unwrap();
        assert!(!text.contains("real"), "{text}");
        let case = Fixture::parse(&text).unwrap();
        assert_eq!(
            case.exchanges[0].request.headers["x-api-key"].as_deref(),
            Some("test-JUPITER_API_KEY")
        );
    }

    #[tokio::test]
    async fn a_secret_spelled_in_escapes_leaves_no_case() {
        // The escapes keep the reply as text, which the package reads as JSON.
        let origin = server("", r#"{"mint":{"usdPrice":1.5,"note":"\u0072eal-key"}}"#).await;
        let origins = BTreeMap::from([("api.jup.ag".to_owned(), origin)]);
        let (dir, mut record) = example("keyed-header", r#"{"ids":["mint"]}"#);
        record.secret = vec![("JUPITER_API_KEY".into(), "real-key".into())];
        let refusal = record.record(origins).await.unwrap_err();
        assert!(refusal.message.contains("escaped form"), "{refusal:?}");
        assert!(!dir.path().join("fixtures").exists());

        let nested = json!({"body": r#"{"note":"\u0072eal-key"}"#});
        assert!(spells(&nested, "real-key") && !spells(&nested, "other"));
    }

    #[tokio::test]
    async fn the_tool_gets_the_whole_reply_and_the_case_the_kept_part() {
        let origin = server("x-next-page: 2\r\nset-cookie: s=1\r\n", r#"{ "a": 1 }"#).await;
        let origins = BTreeMap::from([("api.test".to_owned(), origin)]);
        let live = Live::new(vec![], BTreeMap::new(), origins).unwrap();
        let seen = Seen {
            method: "GET".into(),
            host: "api.test".into(),
            path: "/".into(),
            raw_query: String::new(),
            headers: BTreeMap::from([
                ("host".into(), "api.test".into()),
                ("x-timestamp".into(), "1".into()),
            ]),
            body: vec![],
        };
        let reply = live.answer(&seen).await.unwrap();
        assert_eq!(reply.headers["x-next-page"], "2");
        assert_eq!(reply.body, json!(r#"{ "a": 1 }"#));
        assert!(!reply.headers.contains_key("content-length"));
        let answers = live.seen.lock().unwrap();
        let kept = &answers.exchanges[0].reply;
        assert_eq!(kept.headers.keys().collect::<Vec<_>>(), ["content-type"]);
        assert_eq!(kept.body, json!({"a": 1}));
        assert_eq!(
            answers.headers[0].keys().collect::<Vec<_>>(),
            ["x-timestamp"]
        );
    }

    #[tokio::test]
    async fn a_host_that_does_not_answer_leaves_no_case() {
        let origins = BTreeMap::from([("coins.llama.fi".to_owned(), "http://127.0.0.1:1".into())]);
        let (dir, record) = example("hello-reader", r#"{"coins":["coingecko:ethereum"]}"#);
        let refusal = record.record(origins).await.unwrap_err();
        assert!(refusal.message.contains("got no answer"), "{refusal:?}");
        assert!(!dir.path().join("fixtures").exists());
    }

    #[test]
    fn json_is_kept_readable_only_when_no_digit_is_lost() {
        assert_eq!(
            readable(r#"{ "b": 1, "a": 2 }"#.into()),
            json!({"a": 2, "b": 1})
        );
        let wide = r#"{"wei":123456789012345678901234567890}"#;
        assert_eq!(readable(wide.into()), json!(wide));
        assert_eq!(readable("\"text\"".into()), json!("\"text\""));
    }

    #[test]
    fn a_chain_is_a_name_an_id_or_a_cluster() {
        assert_eq!(
            rpc("base=u?a=b"),
            Ok((AgentChain::Evm(8453), "u?a=b".into()))
        );
        assert_eq!(rpc("31337=u"), Ok((AgentChain::Evm(31337), "u".into())));
        for (name, cluster) in [("solana", "mainnet-beta"), ("devnet", "devnet")] {
            let chain = AgentChain::Svm(cluster.into());
            assert_eq!(rpc(&format!("{name}=u")), Ok((chain, "u".into())));
        }
        assert!(rpc("nowhere=u").is_err());
    }
}
