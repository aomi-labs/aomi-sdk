//! Exercise each reader through Multicall3, both natively and as a
//! compiled component in the sandbox. Run summarize.py after replay to
//! compare correctness, call counts and timings with any local live run.
//!
//! ```text
//! portfolio-harness live            # every read goes to the RPC; replies recorded
//! portfolio-harness replay [runs]   # every read from the recording; nothing leaves
//! ```
//!
//! Live reads use the Alchemy key file named by `ALCHEMY_KEY_FILE` (default
//! `~/.config/aomi-unified-packages/alchemy.key`); the key is never printed.
//! Components are read from `target/wasm32-wasip2/release/<crate>.wasm`.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aomi_sandbox::{
    Chain, Error, ErrorCode, HostServices, PackageConfig, PackageModule, ReadContext, ReadError,
    ReadReply, Sandbox, SimRequest, SimResult, View,
};
use aomi_sdk::alloy::primitives::U256;
use aomi_sdk::bindings::exports::aomi::package::reader::Guest as ReaderGuest;
use aomi_sdk::testing::{self, ChainHost};
use serde_json::{Value, json};

/// Reads batch through Multicall3 (the SDK's only transport).
const MODE: &str = "multicall";
const METHODS_WITH_BLOCK: [&str; 4] = [
    "eth_call",
    "eth_getBalance",
    "eth_getTransactionCount",
    "eth_getCode",
];

// ---------------------------------------------------------------- the chain

#[derive(Clone, Copy, Default, Debug)]
struct Stats {
    /// JSON-RPC calls the backend makes.
    rpc: u64,
    /// HTTP round trips to the RPC provider (a JSON-RPC batch is one).
    http: u64,
}

type Job = (u64, Value, mpsc::Sender<Result<Value, String>>);

/// Throttling retries against the RPC provider: a timing taken while it is
/// non-zero measures the provider's rate limit, not the reader.
static RETRIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Recorded chain replies, keyed by chain, block, method and params. Live, it
/// asks the RPC (through one HTTP worker thread) and records; replaying, it
/// answers only from the recording.
struct Store {
    path: PathBuf,
    live: Option<Mutex<mpsc::Sender<Job>>>,
    entries: Mutex<BTreeMap<String, Value>>,
    stats: Mutex<Stats>,
}

impl Store {
    fn open(path: PathBuf, live: bool) -> Self {
        let entries = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            path,
            live: live.then(|| Mutex::new(http_worker())),
            entries: Mutex::new(entries),
            stats: Mutex::default(),
        }
    }

    fn save(&self) {
        let entries = self.entries.lock().unwrap();
        let text = serde_json::to_string_pretty(&*entries).unwrap();
        std::fs::write(&self.path, text).unwrap();
    }

    fn take_stats(&self) -> Stats {
        std::mem::take(&mut *self.stats.lock().unwrap())
    }

    fn key(chain: u64, block: Option<u64>, method: &str, params: &Value) -> String {
        format!(
            "{chain}|{}|{method}|{params}",
            block.map_or("latest".into(), |b| b.to_string())
        )
    }

    /// Params as sent to the RPC: the view's block in place of "latest".
    fn pinned(method: &str, params: &Value, block: Option<u64>) -> Value {
        let mut params = params.clone();
        if let (Some(block), true) = (block, METHODS_WITH_BLOCK.contains(&method)) {
            let tag = json!(format!("{block:#x}"));
            match params.as_array_mut() {
                Some(a) if a.len() >= 2 => a[1] = tag,
                Some(a) => a.push(tag),
                None => {}
            }
        }
        params
    }

    fn entry(reply: &Value) -> Value {
        match reply.get("error") {
            Some(e) => json!({ "error": e.get("message").cloned().unwrap_or(e.clone()) }),
            None => json!({ "result": reply.get("result").cloned().unwrap_or(Value::Null) }),
        }
    }

    fn answer(entry: &Value) -> Result<Value, String> {
        match entry.get("error") {
            Some(e) => Err(e.as_str().map_or(e.to_string(), str::to_owned)),
            None => Ok(entry["result"].clone()),
        }
    }

    fn lookup(&self, key: &str) -> Result<Value, String> {
        match self.entries.lock().unwrap().get(key) {
            Some(entry) => Self::answer(entry),
            None => Err(format!("not recorded: {key}")),
        }
    }

    fn send(&self, chain: u64, body: Value) -> Result<Value, String> {
        let (tx, rx) = mpsc::channel();
        let live = self.live.as_ref().expect("live");
        live.lock().unwrap().send((chain, body, tx)).unwrap();
        rx.recv().unwrap()
    }

    fn one(
        &self,
        chain: u64,
        block: Option<u64>,
        method: &str,
        params: &Value,
    ) -> Result<Value, String> {
        self.stats.lock().unwrap().rpc += 1;
        let key = Self::key(chain, block, method, params);
        if self.live.is_none() {
            return self.lookup(&key);
        }
        self.stats.lock().unwrap().http += 1;
        let body = json!({
            "jsonrpc": "2.0", "id": 1, "method": method,
            "params": Self::pinned(method, params, block),
        });
        let entry = Self::entry(&self.send(chain, body)?);
        self.entries.lock().unwrap().insert(key, entry.clone());
        Self::answer(&entry)
    }
}

/// One thread owns the blocking HTTP client, outside any async runtime.
fn http_worker() -> mpsc::Sender<Job> {
    let key_file = std::env::var("ALCHEMY_KEY_FILE").unwrap_or_else(|_| {
        format!(
            "{}/.config/aomi-unified-packages/alchemy.key",
            std::env::var("HOME").unwrap()
        )
    });
    let key = std::fs::read_to_string(&key_file)
        .expect("the Alchemy key file")
        .trim()
        .to_owned();
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap();
        for (chain, body, reply) in rx {
            let net = match chain {
                1 => "eth-mainnet",
                8453 => "base-mainnet",
                42161 => "arb-mainnet",
                _ => {
                    let _ = reply.send(Err(format!("no RPC for chain {chain}")));
                    continue;
                }
            };
            let url = format!("https://{net}.g.alchemy.com/v2/{key}");
            let mut result = Err("no attempt".to_owned());
            for attempt in 0..8 {
                result = match client.post(&url).json(&body).send() {
                    Ok(r) if r.status().as_u16() == 429 => Err("rate limited".to_owned()),
                    Ok(r) => r.json::<Value>().map_err(|e| e.without_url().to_string()),
                    // Never the URL: it holds the key.
                    Err(e) => Err(e.without_url().to_string()),
                };
                // A throttled batch item comes back as an error inside a 200.
                let throttled = |v: &Value| {
                    let e = &v["error"];
                    e["code"] == 429
                        || e["message"]
                            .as_str()
                            .is_some_and(|m| m.contains("compute units"))
                };
                let retry = match &result {
                    Ok(Value::Array(items)) => items.iter().any(throttled),
                    Ok(v) => throttled(v),
                    Err(_) => true,
                };
                if !retry {
                    break;
                }
                RETRIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(1000 << attempt.min(3)));
            }
            let _ = reply.send(result);
        }
    });
    tx
}

/// The backend side of the sandbox: chain reads from the store.
struct Services(Arc<Store>);

#[async_trait::async_trait]
impl HostServices for Services {
    async fn secret(
        &self,
        _: &str,
        _: &str,
        _: aomi_sandbox::SecretOwner,
        _: Option<&str>,
    ) -> Option<String> {
        None
    }

    async fn evm_read(
        &self,
        chain_id: u64,
        view: &View,
        method: &str,
        params: &Value,
    ) -> Result<ReadReply, Error> {
        let block = match view {
            View::Block(b) => Some(*b),
            _ => None,
        };
        let reply = tokio::task::block_in_place(|| self.0.one(chain_id, block, method, params));
        reply
            .map(|v| ReadReply {
                result: v.to_string(),
                at: block,
            })
            .map_err(|m| Error::new(ErrorCode::ChainReadFailed, m))
    }

    async fn svm_read(&self, _: &str, _: &str, _: &Value) -> Result<ReadReply, Error> {
        Err(Error::new(
            ErrorCode::ChainReadFailed,
            "no Solana in the spike",
        ))
    }

    async fn simulate(&self, _: &SimRequest) -> Result<SimResult, Error> {
        Err(Error::new(
            ErrorCode::ChainReadFailed,
            "no simulation in the spike",
        ))
    }
}

/// The native side: the SDK's chain imports answered from the store, with
/// the same read accounting as the sandbox but no limit.
struct Native {
    store: Arc<Store>,
    reads: Cell<u32>,
}

fn guest_block(view: &aomi_sdk::chain::View) -> Option<u64> {
    match view {
        aomi_sdk::chain::View::Block(b) => Some(*b),
        _ => None,
    }
}

impl ChainHost for Native {
    fn evm_read(
        &self,
        chain_id: u64,
        view: &aomi_sdk::chain::View,
        method: &str,
        params: &str,
    ) -> Result<testing::ReadReply, testing::HostError> {
        self.reads.set(self.reads.get() + 1);
        let block = guest_block(view);
        let params: Value = serde_json::from_str(params).unwrap();
        (self.store.one(chain_id, block, method, &params))
            .map(|v| testing::ReadReply {
                result: v.to_string(),
                at: block,
            })
            .map_err(|message| testing::HostError {
                code: "chain_read_failed".into(),
                message,
            })
    }
}

// ---------------------------------------------------------------- results

/// (contract, role, asset, amount), lowercase.
type Legs = Vec<(String, String, String, String)>;

fn role(debug: String) -> String {
    // `LegRole::TotalSupply` -> `total-supply`
    let name = debug.rsplit("::").next().unwrap_or_default();
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

macro_rules! legs_of {
    ($positions:expr) => {{
        let mut legs: Legs = Vec::new();
        for p in $positions {
            for l in &p.legs {
                legs.push((
                    p.contract.clone(),
                    role(format!("{:?}", l.role)),
                    l.asset.clone(),
                    l.amount.clone(),
                ));
            }
        }
        legs
    }};
}

/// Adds `derived` legs for pool shares: reserve * held / total supply.
fn derive(legs: &mut Legs) {
    let mut extra = Vec::new();
    let contracts: Vec<String> = legs.iter().map(|l| l.0.clone()).collect();
    for c in contracts.iter().collect::<std::collections::BTreeSet<_>>() {
        let find = |r: &str| {
            legs.iter()
                .find(|l| &l.0 == c && l.1 == r)
                .map(|l| l.3.parse::<U256>().unwrap())
        };
        let (Some(held), Some(supply)) = (find("held"), find("total-supply")) else {
            continue;
        };
        for l in legs.iter().filter(|l| &l.0 == c && l.1 == "reserve") {
            let reserve: U256 = l.3.parse().unwrap();
            let amount = if supply.is_zero() {
                U256::ZERO
            } else {
                reserve * held / supply
            };
            extra.push((c.clone(), "derived".into(), l.2.clone(), amount.to_string()));
        }
    }
    legs.extend(extra);
}

/// Exact match of every expected leg; nonzero legs nobody expected.
fn check(legs: &Legs, expect: &[Value]) -> Value {
    let mut matched = 0;
    let mut wrong = Vec::new();
    for e in expect {
        let key = (
            e["contract"].as_str().unwrap(),
            e["role"].as_str().unwrap(),
            e["asset"].as_str().unwrap(),
        );
        match legs
            .iter()
            .find(|l| (l.0.as_str(), l.1.as_str(), l.2.as_str()) == key)
        {
            Some(l) if l.3 == e["amount"].as_str().unwrap() => matched += 1,
            Some(l) => wrong.push(json!({ "leg": e, "got": l.3 })),
            None => wrong.push(json!({ "leg": e, "got": null })),
        }
    }
    let extra: Vec<_> = (legs.iter())
        .filter(|l| {
            l.3 != "0"
                && matches!(
                    l.1.as_str(),
                    "held" | "underlying" | "supplied" | "borrowed"
                )
        })
        .filter(|l| {
            !expect.iter().any(|e| {
                (
                    e["contract"].as_str(),
                    e["role"].as_str(),
                    e["asset"].as_str(),
                ) == (Some(&l.0), Some(&l.1), Some(&l.2))
            })
        })
        .map(|l| json!([l.0, l.1, l.2, l.3]))
        .collect();
    json!({ "expected": expect.len(), "matched": matched, "wrong": wrong, "extra_nonzero": extra })
}

// ---------------------------------------------------------------- runs

fn read_context(case: &Value) -> (Chain, Option<u64>) {
    (
        Chain::Evm(case["chain_id"].as_u64().unwrap()),
        case["block"].as_u64(),
    )
}

fn addresses(case: &Value) -> Vec<String> {
    (case["items"].as_array().unwrap().iter())
        .map(|i| i.as_str().unwrap().to_owned())
        .collect()
}

/// One case natively, through the package's own `package!` glue.
fn native(case: &Value, store: &Arc<Store>) -> Value {
    let host = Rc::new(Native {
        store: store.clone(),
        reads: Cell::new(0),
    });
    let reader = case["reader"].as_str().unwrap().to_owned();
    let (chain, block) = read_context(case);
    let ctx = aomi_sdk::bindings::aomi::package::types::ReadContext {
        chain: match chain {
            Chain::Evm(id) => aomi_sdk::Chain::Evm(id),
            Chain::Svm(c) => aomi_sdk::Chain::Svm(c),
        },
        block,
    };
    let package = case["package"].as_str().unwrap();
    let start = Instant::now();
    let out = testing::with_chain_host(host.clone(), || {
        if case["op"] == "confirm" {
            let contract = case["items"][0].as_str().unwrap().to_owned();
            let r = match package {
                "uniswap-v2" => {
                    <uniswap_v2::AomiPackage as ReaderGuest>::confirm(reader, contract, ctx)
                }
                "erc4626" => <erc4626::AomiPackage as ReaderGuest>::confirm(reader, contract, ctx),
                _ => <aave_v3::AomiPackage as ReaderGuest>::confirm(reader, contract, ctx),
            };
            r.map(|b| json!({ "confirmed": b }))
        } else {
            let wallet = case["wallet"].as_str().unwrap().to_owned();
            let items = addresses(case)
                .into_iter()
                .map(aomi_sdk::portfolio::Item::Contract)
                .collect::<Vec<_>>();
            let r = match package {
                "uniswap-v2" => {
                    <uniswap_v2::AomiPackage as ReaderGuest>::read(reader, items, wallet, ctx)
                }
                "erc4626" => {
                    <erc4626::AomiPackage as ReaderGuest>::read(reader, items, wallet, ctx)
                }
                _ => <aave_v3::AomiPackage as ReaderGuest>::read(reader, items, wallet, ctx),
            };
            r.map(|positions| {
                let mut legs = legs_of!(&positions);
                derive(&mut legs);
                json!({ "positions": positions.len(), "legs": legs })
            })
        }
    });
    let ms = start.elapsed().as_secs_f64() * 1e3;
    finish(
        case,
        out.map_err(|e| format!("[{}] {}", e.code, e.message)),
        host.reads.get(),
        ms,
        store,
    )
}

/// One case as the compiled component in the sandbox.
async fn sandboxed(
    case: &Value,
    store: &Arc<Store>,
    sandbox: &Sandbox,
    module: &PackageModule,
) -> Value {
    let reader = case["reader"].as_str().unwrap().to_owned();
    let (chain, block) = read_context(case);
    let ctx = ReadContext { chain, block };
    let services: Arc<dyn HostServices> = Arc::new(Services(store.clone()));
    let start = Instant::now();
    let failed = |e: ReadError| match e {
        ReadError::Package(e) => format!("[{}] {}", e.code, e.message),
        ReadError::Host(e) => format!("[{}] {}", e.code.as_str(), e.message),
    };
    let (out, reads) = if case["op"] == "confirm" {
        let contract = case["items"][0].as_str().unwrap();
        let o = sandbox
            .confirm(module, &reader, contract, ctx, services)
            .await;
        (
            o.result.map(|b| json!({ "confirmed": b })).map_err(failed),
            o.chain_reads,
        )
    } else {
        let wallet = case["wallet"].as_str().unwrap();
        let o = (sandbox.read(
            module,
            &reader,
            &addresses(case)
                .into_iter()
                .map(aomi_sandbox::Item::Contract)
                .collect::<Vec<_>>(),
            wallet,
            ctx,
            services,
        ))
        .await;
        let out = o.result.map_err(failed).map(|positions| {
            let mut legs = legs_of!(&positions);
            derive(&mut legs);
            json!({ "positions": positions.len(), "legs": legs })
        });
        (out, o.chain_reads)
    };
    let ms = start.elapsed().as_secs_f64() * 1e3;
    finish(case, out, reads, ms, store)
}

fn finish(case: &Value, out: Result<Value, String>, reads: u32, ms: f64, store: &Store) -> Value {
    let stats = store.take_stats();
    let mut row = json!({ "host_reads": reads, "rpc": stats.rpc, "http": stats.http, "ms": ms });
    match out {
        Err(e) => row["error"] = json!(e),
        Ok(v) if case["op"] == "confirm" => {
            row["confirmed"] = v["confirmed"].clone();
            row["correct"] = json!(v["confirmed"] == case["expect_confirm"]);
        }
        Ok(v) => {
            let legs: Legs = serde_json::from_value(v["legs"].clone()).unwrap();
            let checked = check(&legs, case["expect"].as_array().unwrap());
            row["correct"] = json!(checked["wrong"].as_array().unwrap().is_empty());
            row["positions"] = v["positions"].clone();
            row["legs"] = v["legs"].clone();
            row["check"] = checked;
        }
    }
    row
}

fn median(mut xs: Vec<f64>) -> f64 {
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    xs[xs.len() / 2]
}

fn main() {
    let only = std::env::var("MODES").unwrap_or_default();
    if !only.is_empty() && !only.split(',').any(|m| m == MODE) {
        eprintln!("Only {MODE} is supported. No report was written.");
        std::process::exit(2);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let live = args.first().map(String::as_str) == Some("live");
    let runs: usize = match live {
        true => 1,
        false => args.get(1).and_then(|r| r.parse().ok()).unwrap_or(5),
    };
    let filter: Vec<&String> = args.iter().skip(if live { 1 } else { 2 }).collect();
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = here.join("../../..");
    let cases: Vec<Value> =
        serde_json::from_slice(&std::fs::read(here.join("cases.json")).unwrap()).unwrap();
    // The HTTP worker starts here, before the runtime.
    let store = Arc::new(Store::open(here.join("recordings.json"), live));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let sandbox = Sandbox::new().unwrap();
    let mut modules = BTreeMap::new();
    let mut compile = BTreeMap::new();
    for (package, file) in [
        ("erc4626", "erc4626"),
        ("uniswap-v2", "uniswap_v2"),
        ("aave-v3", "aave_v3"),
    ] {
        let wasm =
            std::fs::read(root.join(format!("target/wasm32-wasip2/release/{file}.wasm"))).unwrap();
        let config: PackageConfig = serde_json::from_value(json!({
            "package": { "name": package },
            "limits": { "chain_reads": 128, "timeout_s": 120 },
        }))
        .unwrap();
        let start = Instant::now();
        let module = rt
            .block_on(PackageModule::new(&sandbox, &wasm, config, package.into()))
            .unwrap_or_else(|e| panic!("{package}: {e:?}"));
        compile.insert(package, json!({ "ms": start.elapsed().as_secs_f64() * 1e3, "wasm_bytes": wasm.len(), "readers": module.manifest().readers.iter().map(|r| json!({"name": r.name, "part": r.part})).collect::<Vec<_>>() }));
        modules.insert(package, module);
    }
    let mut report = Vec::new();
    for case in &cases {
        let id = case["id"].as_str().unwrap();
        if !filter.is_empty() && !filter.iter().any(|f| id.contains(f.as_str())) {
            continue;
        }
        let module = &modules[case["package"].as_str().unwrap()];
        let mut rows = Vec::new();
        for runtime in ["native", "sandbox"] {
            let mut times = Vec::new();
            let mut last = Value::Null;
            let retries = RETRIES.load(std::sync::atomic::Ordering::Relaxed);
            for _ in 0..runs {
                if live {
                    // Let the provider's per-second budget refill first.
                    std::thread::sleep(Duration::from_millis(1500));
                }
                // Native runs on its own thread: the SDK's native host is
                // thread-local and the live store blocks.
                last = match runtime {
                    "native" => {
                        std::thread::scope(|s| s.spawn(|| native(case, &store)).join().unwrap())
                    }
                    _ => rt.block_on(sandboxed(case, &store, &sandbox, module)),
                };
                times.push(last["ms"].as_f64().unwrap());
            }
            last["ms"] = json!(median(times));
            last["runtime"] = json!(runtime);
            last["throttled"] = json!(RETRIES.load(std::sync::atomic::Ordering::Relaxed) - retries);
            println!(
                "{id:<24} {MODE:<9} {runtime:<7} reads {:>4} rpc {:>4} http {:>4} {:>9.2} ms thr {} {}",
                last["host_reads"],
                last["rpc"],
                last["http"],
                last["ms"].as_f64().unwrap(),
                last["throttled"],
                match (&last["error"], &last["correct"]) {
                    (Value::String(e), _) => format!("ERROR {e}"),
                    (_, Value::Bool(true)) => "ok".into(),
                    _ => format!("WRONG {}", last["check"]),
                }
            );
            rows.push(last);
        }
        report.push(json!({ "case": id, "mode": MODE, "items": case["items"].as_array().unwrap().len(), "runs": rows }));
    }
    if live {
        store.save();
    }
    let out = here.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let name = if live { "live.json" } else { "replay.json" };
    let text =
        serde_json::to_string_pretty(&json!({ "compile": compile, "results": report })).unwrap();
    std::fs::write(out.join(name), text).unwrap();
}
