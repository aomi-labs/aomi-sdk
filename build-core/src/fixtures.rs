//! `test`: every fixture case of a package (`fixtures/<case>.json`, the
//! public format in [`aomi_sdk::fixture`]) run on the built component in the
//! real sandbox: allowlist, pacing, secret injection, HTTP records and limits
//! all apply. Each HTTP request is answered from the case's recorded
//! exchanges by a local mock, each chain read and simulation from its
//! recorded replies; nothing reaches the network. A case passes when
//! [`aomi_sdk::fixture::verdict`] holds, the same judgment the native mock
//! host in `aomi_sdk::testing` makes, what it returned holds against the tool's
//! output schema ([`aomi_sdk::fixture::check_output`]), and the transactions a `prepared`
//! outcome stages meet the package's own `[contracts]` rows ([`crate::legs`]).
//!
//! A file in `fixtures/` without both `tool` and `expect` is not a case
//! (codec samples and other unit-test data sit there too).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use aomi_sandbox::bindings::aomi::package::simulation::{
    SimCall as WitSimCall, SimLog as WitSimLog, SimOutcome as WitSimOutcome, SimRead as WitSimRead,
    SimStatus as WitSimStatus,
};
use aomi_sandbox::bindings::aomi::package::types::{
    ChainFamily, ContinuationData, PreparedReply, SignReply, SignRequest, StageKind, Wallet,
    WalletKind,
};
use aomi_sandbox::trace::Summary;
use aomi_sandbox::{
    Binding, CallContext, CallOutput, Capabilities, Chain, Error, ErrorCode, HostServices, Outcome,
    PackageConfig, PackageModule, Purpose, ReadReply, Sandbox, SecretOwner, SimRequest, SimResult,
    View,
};
use aomi_sdk::fixture::{
    self, AgentChain, Exchanges, Fixture, Observed, Replies, Seen, check_output, hex, unhex,
    verdict,
};
use aomi_spec::guards::PackageGuards;
use aomi_spec::{Bundle, EvaluatorIds, Release};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::Refusal;
use crate::legs::Legs;
use crate::record::Live;

/// The checks a local run cannot make, because they need Aomi's built-in
/// guard rows, chain state or the staging host: where each one runs.
fn host_checks() -> Value {
    json!({
        "publish": [
            "evaluator deployments compared with Aomi's built-in rows",
            "blocking [contracts] checks on transfers and approvals of catalogue tokens",
            "verify coverage: whether builtin/evm|svm/<protocol> covers each verify write",
        ],
        "stage": [
            "Aomi's built-in rows and evaluators: verify writes, guards.json evaluators and tables, calls no [contracts] write declares",
            "approval token standards from the host catalogue and other verified packages; approvals of any catalogue ERC-20 (approval_spender = true)",
            "Solana token-account owners (token_owner checks)",
            "signature chain scope, signer and continuation",
            "the full assessment: approval exposure, nested calls, simulation",
        ],
    })
}

/// Runs the cases of the package at `folder` (all of them, or the stems in
/// `only`) on its component: `wasm`, else `folder/package.wasm`. The package
/// is packed and checked as `check` does first.
pub async fn run(folder: &Path, wasm: Option<&Path>, only: &[String]) -> Result<Value, Refusal> {
    let bundle = Bundle::pack(folder, wasm, &EvaluatorIds, &crate::built_by())?;
    run_bundle(folder, &bundle, only).await
}

pub async fn run_bundle(folder: &Path, bundle: &Bundle, only: &[String]) -> Result<Value, Refusal> {
    let sandbox = Sandbox::local_only().map_err(|e| Refusal::new("sandbox", e.to_string()))?;
    let checked = bundle
        .check(&sandbox, "local", &aomi_spec::TokenRegistry::default())
        .await?;
    let cases = cases(folder, only)?;
    let name = bundle.manifest().config.package.name.clone();
    let package = Package::of(&sandbox, bundle, &checked.release)?;
    if package.is_none() && !cases.is_empty() {
        return Err(Refusal::new(
            "fixture_invalid",
            "a text-only package has no tools, so its fixtures cannot run",
        ));
    }
    let mut reports = Vec::new();
    for (case, value) in cases {
        let package = package.as_ref().expect("cases need a component");
        let report = match package.run(value).await {
            Ok(legs) if legs.iter().any(|leg| leg["result"] == "fail") => json!({
                "case": case, "result": "fail",
                "message": "a staged transaction fails the package's [contracts] rows",
                "legs": legs,
            }),
            Ok(legs) if legs.is_empty() => json!({ "case": case, "result": "pass" }),
            Ok(legs) => json!({ "case": case, "result": "pass", "legs": legs }),
            Err(message) => json!({ "case": case, "result": "fail", "message": message }),
        };
        reports.push(report);
    }
    let failed: Vec<&str> = (reports.iter())
        .filter(|r| r["result"] == "fail")
        .filter_map(|r| r["case"].as_str())
        .collect();
    let mut report = json!({
        "package": name,
        "digest": bundle.digest(),
        "version": checked.release.version,
        "engine": checked.release.engine,
        "provenance": checked.release.provenance,
        "passed": reports.len() - failed.len(),
        "failed": failed.len(),
        "cases": reports,
        "host_checks": host_checks(),
    });
    if !failed.is_empty() {
        report["error"] = json!({
            "code": "fixtures_failed",
            "message": format!(
                "{} of {} cases failed: {}",
                failed.len(),
                report["cases"].as_array().map_or(0, Vec::len),
                failed.join(", ")
            ),
        });
    }
    Ok(report)
}

/// The cases in `folder/fixtures`, by file stem in name order: each file
/// with both `tool` and `expect`. Every stem in `only` must be one.
fn cases(folder: &Path, only: &[String]) -> Result<Vec<(String, Value)>, Refusal> {
    let dir = folder.join("fixtures");
    let mut cases = BTreeMap::new();
    if dir.is_dir() {
        let entries = std::fs::read_dir(&dir).map_err(|e| Refusal::io(&dir, e))?;
        for entry in entries {
            let path = entry.map_err(|e| Refusal::io(&dir, e))?.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let text = std::fs::read_to_string(&path).map_err(|e| Refusal::io(&path, e))?;
            let value: Value = serde_json::from_str(&text)
                .map_err(|e| Refusal::new("fixture_invalid", format!("{}: {e}", path.display())))?;
            if value.get("tool").is_none() || value.get("expect").is_none() {
                continue;
            }
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            cases.insert(stem.into_owned(), value);
        }
    }
    if let Some(missing) = only.iter().find(|case| !cases.contains_key(*case)) {
        return Err(Refusal::new(
            "fixture_invalid",
            format!("no case {missing} in {}", dir.display()),
        ));
    }
    if !only.is_empty() {
        cases.retain(|case, _| only.contains(case));
    }
    Ok(cases.into_iter().collect())
}

/// The checked package, compiled once; each case loads it on a fresh
/// sandbox, so cases never share pacing buckets.
pub(crate) struct Package {
    digest: String,
    compiled: Vec<u8>,
    config: PackageConfig,
    pace_key: String,
    guards: Option<PackageGuards>,
}

impl Package {
    /// The bundle's component, or `None` for a text-only package.
    pub fn of(
        sandbox: &Sandbox,
        bundle: &Bundle,
        release: &Release,
    ) -> Result<Option<Self>, Refusal> {
        let Some(wasm) = bundle.wasm() else {
            return Ok(None);
        };
        let config = bundle.manifest().config.clone();
        Ok(Some(Self {
            digest: bundle.digest().to_owned(),
            compiled: sandbox
                .precompile(wasm)
                .map_err(|e| Refusal::new("not_a_component", e.message))?,
            pace_key: format!("local/{}", config.package.name),
            config,
            guards: release.guards.clone(),
        }))
    }

    /// Runs one case; `Ok` holds the staged transactions' `[contracts]` checks.
    pub async fn run(&self, value: Value) -> Result<Vec<Value>, String> {
        let fixture = Fixture::from_value(value)?;
        let exchanges = Arc::new(Mutex::new(fixture.exchanges()));
        let replies = Arc::new(Mutex::new(fixture.replies()));
        let chains = fixture.chains(&replies.lock().unwrap());
        let services = Arc::new(Services {
            secrets: fixture.secrets.clone(),
            replies: replies.clone(),
            signed_tx: fixture
                .continuation
                .as_ref()
                .and_then(|c| c.signed_tx.clone()),
        });
        let upstream = Upstream::Recorded(exchanges.clone());
        let (observed, records, traced) = self.call(&fixture, chains, upstream, services).await?;
        verdict(
            &fixture.expect,
            &observed,
            fixture.trace.as_ref(),
            traced.as_ref(),
            &replies.lock().unwrap(),
            &exchanges.lock().unwrap(),
            records,
        )?;
        Ok(match &observed {
            Observed::Prepared(prepared) => Legs {
                guards: self.guards.as_ref(),
                evm_wallet: fixture.evm_wallet.as_deref(),
                svm_wallet: fixture.svm_wallet.as_deref(),
                svm_cluster: fixture.svm_cluster.as_deref(),
            }
            .check(prepared),
            _ => Vec::new(),
        })
    }

    /// The case's tool call in a fresh sandbox, answered by `upstream` and `services`.
    pub async fn call(
        &self,
        fixture: &Fixture,
        chains: Vec<AgentChain>,
        upstream: Upstream,
        services: Arc<dyn HostServices>,
    ) -> Result<(Observed, usize, Option<Summary>), String> {
        let mut config = self.config.clone();
        let unlisted = &fixture.unlisted;
        config.network.hosts.retain(|host| !unlisted.contains(host));
        (config.network.pace).retain(|pace| !unlisted.contains(&pace.host));
        let mut sandbox = Sandbox::local_only().map_err(|e| e.to_string())?;
        // SAFETY: `compiled` is `Sandbox::precompile` output this process
        // made in `run`, held only in its memory.
        let module = unsafe {
            PackageModule::precompiled(
                &sandbox,
                self.digest.clone(),
                &self.compiled,
                config,
                self.pace_key.clone(),
            )
        }
        .await
        .map_err(|e| format!("load: {e}"))?;
        // Loading calls describe() again. Only the tool call may consume case exchanges.
        let hosts = &module.config().network.hosts;
        let mock = Mock::start(hosts.clone(), upstream).await?;
        for host in hosts {
            sandbox.resolve(host, mock.addr);
        }
        let output = sandbox
            .call(
                &module,
                &fixture.tool,
                &fixture.args.to_string(),
                context(fixture, chains),
                services,
            )
            .await;
        mock.task.abort();
        let (observed, records, traced) = observe(output, &self.config.capabilities)?;
        let tools = &module.manifest().tools;
        if let Some(tool) = tools.iter().find(|t| t.name == fixture.tool) {
            check_output(&tool.schema, &observed)?;
        }
        Ok((observed, records, traced))
    }
}

/// The call's context as the fixture describes it: a signed-in account
/// (person slots resolve only for one), agent `aomi/main`, the case's
/// wallets and the chains its recorded replies name.
fn context(fixture: &Fixture, chains: Vec<AgentChain>) -> CallContext {
    let wallet = |family, address: &Option<String>, active_chain| {
        Some(Wallet {
            family,
            address: address.clone()?,
            kind: WalletKind::Browser,
            active_chain,
            operating_address: None,
        })
    };
    CallContext {
        call_id: "call-1".into(),
        thread_id: "thread-1".into(),
        account_id: Some("account-1".into()),
        agent_id: "aomi/main".into(),
        wallets: [
            wallet(
                ChainFamily::Svm,
                &fixture.svm_wallet,
                fixture.svm_cluster.clone().map(Chain::Svm),
            ),
            wallet(ChainFamily::Evm, &fixture.evm_wallet, None),
        ]
        .into_iter()
        .flatten()
        .collect(),
        chains: (chains.into_iter())
            .map(|chain| match chain {
                AgentChain::Evm(id) => Chain::Evm(id),
                AgentChain::Svm(cluster) => Chain::Svm(cluster),
            })
            .collect(),
        public: false,
        continuation: fixture.continuation.as_ref().map(|c| ContinuationData {
            commit_id: c.commit_id.clone(),
            state: c.state.to_string(),
            signature: c.signature.clone(),
            tx_hash: c.tx_hash.clone(),
            commit_state: c.commit_state.clone(),
            source_tx_id: c.source_tx_id.clone(),
        }),
    }
}

/// What the call produced, in the form a fixture's `expect` is written in,
/// its HTTP record count and the trace summary it set.
fn observe(
    output: Result<CallOutput, Error>,
    capabilities: &Capabilities,
) -> Result<(Observed, usize, Option<Summary>), String> {
    let refused = |e: Error| Observed::Refused {
        code: e.code.as_str().to_owned(),
        message: e.message,
    };
    let out = match output {
        Ok(out) => out,
        Err(e) => return Ok((refused(e), 0, None)),
    };
    let parse = |text: &str| serde_json::from_str::<Value>(text).map_err(|e| e.to_string());
    if let Ok(outcome) = &out.result
        && let Err(e) = outcome.check_capabilities(capabilities)
    {
        return Ok((refused(e), out.records.len(), None));
    }
    let observed = match &out.result {
        Ok(Outcome::Data(reply)) => Observed::Data(parse(&reply.value)?),
        Ok(Outcome::Prepared(reply)) => Observed::Prepared(prepared(reply)?),
        Ok(Outcome::Sign(reply)) => Observed::Sign(sign(reply)?),
        Err(e) => Observed::Error {
            code: e.code.clone(),
            message: e.message.clone(),
        },
    };
    Ok((observed, out.records.len(), out.trace))
}

fn json_text(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}

/// A `prepared` reply as its expectation is written:
/// `{summary, txs: [{stage, args, evidence?, follow_up?}]}`.
fn prepared(reply: &PreparedReply) -> Result<Value, String> {
    let txs = reply.txs.iter().map(|tx| {
        let mut value = json!({
            "stage": match tx.stage {
                StageKind::EvmStageTx => "evm-stage-tx",
                StageKind::SvmStageIx => "svm-stage-ix",
                StageKind::SvmStageTx => "svm-stage-tx",
            },
            "args": json_text(&tx.args)?,
        });
        if let Some(record) = tx.evidence {
            value["evidence"] = record.into();
        }
        if let Some(f) = &tx.follow_up {
            value["follow_up"] = json!({
                "tool": f.tool, "note": f.note, "data": json_text(&f.data)?,
            });
        }
        Ok(value)
    });
    Ok(json!({
        "summary": json_text(&reply.summary)?,
        "txs": txs.collect::<Result<Vec<_>, String>>()?,
    }))
}

/// A `sign` reply as its expectation is written: `{summary, request, then}`.
fn sign(reply: &SignReply) -> Result<Value, String> {
    let request = match &reply.request {
        SignRequest::EvmTypedData(r) => json!({
            "typed_data": json_text(&r.typed_data)?,
            "description": r.description,
        }),
        SignRequest::EvmPersonal(r) => json!({
            "personal": r.message,
            "description": r.description,
            "domain": {
                "app": r.domain.app,
                "chain_id": r.domain.chain_id,
                "verifying_contract": r.domain.verifying_contract,
                "purpose": r.domain.purpose,
            },
            "request_kind": r.request_kind,
        }),
        SignRequest::SvmMessage(r) => json!({
            "svm_message": r.message,
            "description": r.description,
            "domain": {
                "app": r.domain.app,
                "cluster": r.domain.cluster,
                "program_id": r.domain.program_id,
                "nonce": r.domain.nonce,
                "purpose": r.domain.purpose,
            },
            "kind": r.kind,
        }),
    };
    let mut then = json!({
        "tool": reply.then.tool,
        "note": reply.then.note,
        "state": json_text(&reply.then.state)?,
    });
    if let Some(at) = reply.then.expires_at {
        then["expires_at"] = at.into();
    }
    Ok(json!({
        "summary": json_text(&reply.summary)?,
        "request": request,
        "then": then,
    }))
}

/// The case's secret slot values and recorded chain replies, as the host's
/// services. A read or simulation no recorded reply answers fails as
/// `chain_read_failed`, and [`Replies::finish`] fails the case.
struct Services {
    secrets: BTreeMap<String, String>,
    replies: Arc<Mutex<Replies>>,
    signed_tx: Option<String>,
}

pub(crate) fn read_failed(message: String) -> Error {
    Error::new(ErrorCode::ChainReadFailed, message)
}

pub(crate) fn fixture_view(view: &View) -> fixture::View {
    match view {
        View::Latest => fixture::View::Latest,
        View::Block(n) => fixture::View::Block(*n),
        View::Staged(ids) => fixture::View::Staged(ids.clone()),
    }
}

/// A fixture has no managed key: a lookup finds none, as in the native mock.
pub(crate) fn managed_wallet(reason: Purpose) -> Result<Option<Binding>, Error> {
    match reason {
        Purpose::Lookup => Ok(None),
        _ => Err(Error::new(
            ErrorCode::SignNotDeclared,
            "managed wallet unavailable",
        )),
    }
}

#[async_trait::async_trait]
impl HostServices for Services {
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
        let mut replies = self.replies.lock().unwrap();
        let reply = replies.evm_read(chain_id, &fixture_view(view), method, params);
        reply.map(read_reply).map_err(read_failed)
    }

    async fn svm_read(
        &self,
        cluster: &str,
        method: &str,
        params: &Value,
    ) -> Result<ReadReply, Error> {
        let mut replies = self.replies.lock().unwrap();
        let reply = replies.svm_read(cluster, method, params);
        reply.map(read_reply).map_err(read_failed)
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

    async fn simulate(&self, request: &SimRequest) -> Result<SimResult, Error> {
        let call = |call: &WitSimCall| fixture::SimCall {
            to: call.to.clone(),
            data: hex(&call.data),
            value: call.value.clone(),
        };
        let asked = fixture::SimRequest {
            chain_id: request.chain_id,
            from: request.from.clone(),
            prefix: request.prefix.clone(),
            calls: request.calls.iter().map(call).collect(),
            reads: (request.reads.iter())
                .map(|read| match read {
                    WitSimRead::Call(c) => fixture::SimRead::Call(call(c)),
                    WitSimRead::Balance(address) => fixture::SimRead::Balance(address.clone()),
                })
                .collect(),
        };
        let result = self.replies.lock().unwrap().simulate(&asked);
        result.and_then(|r| sim_result(&r)).map_err(read_failed)
    }

    async fn continuation_signed_transaction(&self) -> Result<Option<String>, Error> {
        Ok(self.signed_tx.clone())
    }
}

fn read_reply(reply: fixture::ReadReply) -> ReadReply {
    ReadReply {
        result: reply.result,
        at: reply.at,
    }
}

/// A recorded simulation result as the WIT result, hex decoded.
fn sim_result(result: &fixture::SimResult) -> Result<SimResult, String> {
    let calls = result.calls.iter().map(|call| {
        Ok(WitSimOutcome {
            status: match call.status {
                fixture::SimStatus::Succeeded => WitSimStatus::Succeeded,
                fixture::SimStatus::Reverted => WitSimStatus::Reverted,
                fixture::SimStatus::Halted => WitSimStatus::Halted,
                fixture::SimStatus::Failed => WitSimStatus::Failed,
            },
            return_data: unhex(&call.return_data)?,
            gas_used: call.gas_used,
            logs: (call.logs.iter())
                .map(|log| {
                    Ok(WitSimLog {
                        address: log.address.clone(),
                        topics: log
                            .topics
                            .iter()
                            .map(|t| unhex(t))
                            .collect::<Result<_, _>>()?,
                        data: unhex(&log.data)?,
                    })
                })
                .collect::<Result<_, String>>()?,
        })
    });
    let reads = result.reads.iter().map(|read| match read {
        fixture::SimReadResult::Ok(data) => unhex(data).map(Ok),
        fixture::SimReadResult::Err(text) => Ok(Err(text.clone())),
    });
    Ok(SimResult {
        block: result.block,
        block_hash: result.block_hash.clone(),
        calls: calls.collect::<Result<_, String>>()?,
        reads: reads.collect::<Result<_, String>>()?,
    })
}

/// What answers a call's HTTP: the case's recorded exchanges, or the real host.
#[derive(Clone)]
pub(crate) enum Upstream {
    Recorded(Arc<Mutex<Exchanges>>),
    Live(Arc<Live>),
}

/// The local plain-HTTP upstream every allowed host resolves to (the
/// sandbox's `test-resolve`, enabled in this binary only): it answers each
/// request from its [`Upstream`], or 501 when that has no answer. A request for a host the package does not list gets 404.
struct Mock {
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Mock {
    async fn start(hosts: Vec<String>, upstream: Upstream) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("mock upstream: {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let hosts = Arc::new(hosts);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, hosts.clone(), upstream.clone()));
            }
        });
        Ok(Self { addr, task })
    }
}

async fn serve(mut stream: TcpStream, hosts: Arc<Vec<String>>, upstream: Upstream) {
    let Some(seen) = read(&mut stream).await else {
        return;
    };
    let reply = if !hosts.contains(&seen.host) {
        b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec()
    } else {
        let reply = match &upstream {
            Upstream::Recorded(exchanges) => exchanges.lock().unwrap().answer(&seen),
            Upstream::Live(live) => live.answer(&seen).await,
        };
        match reply {
            Some(reply) => {
                let body = reply.body_bytes();
                let mut head = format!("HTTP/1.1 {} Fixture\r\n", reply.status);
                for (name, value) in &reply.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                head.push_str(&format!(
                    "content-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                ));
                [head.into_bytes(), body].concat()
            }
            None => b"HTTP/1.1 501 Unexpected\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                .to_vec(),
        }
    };
    // Half-close, then drain what the client still sends: closing a socket
    // with unread bytes would reset the connection.
    if stream.write_all(&reply).await.is_ok() && stream.shutdown().await.is_ok() {
        let mut rest = [0u8; 1024];
        let drain = async { while matches!(stream.read(&mut rest).await, Ok(n) if n > 0) {} };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), drain).await;
    }
}

/// Reads one HTTP/1.1 request: the head, then a `content-length` or
/// chunked body.
async fn read(stream: &mut TcpStream) -> Option<Seen> {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let end = loop {
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return None,
            Ok(n) => data.extend_from_slice(&buf[..n]),
        }
    };
    let head = String::from_utf8_lossy(&data[..end]).into_owned();
    let mut lines = head.lines();
    let mut start = lines.next()?.split(' ');
    let method = start.next()?.to_owned();
    let target = start.next()?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let headers: BTreeMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let length: usize = headers
        .get("content-length")
        .map_or(Ok(0), |v| v.parse())
        .ok()?;
    let chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.eq_ignore_ascii_case("chunked"));
    let mut body = data.split_off(end);
    while if chunked {
        !body.ends_with(b"0\r\n\r\n")
    } else {
        body.len() < length
    } {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return None,
            Ok(n) => body.extend_from_slice(&buf[..n]),
        }
    }
    if chunked {
        body = unchunk(&body)?;
    }
    Some(Seen {
        method,
        host: headers.get("host").cloned().unwrap_or_default(),
        path: path.to_owned(),
        raw_query: query.to_owned(),
        headers,
        body,
    })
}

/// Joins the chunks of a `transfer-encoding: chunked` body.
fn unchunk(mut rest: &[u8]) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let line = rest.windows(2).position(|w| w == b"\r\n")?;
        let size =
            usize::from_str_radix(std::str::from_utf8(&rest[..line]).ok()?.trim(), 16).ok()?;
        rest = &rest[line + 2..];
        if size == 0 {
            return Some(body);
        }
        body.extend_from_slice(rest.get(..size)?);
        rest = rest.get(size + 2..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn describing_a_case_cannot_consume_its_recorded_exchange() {
        let config = toml::from_str(
            r#"
            [package]
            name = "describe-http"
            [network]
            hosts = ["describe.invalid"]
        "#,
        )
        .unwrap();
        let package = Package {
            digest: "fixture".into(),
            compiled: Sandbox::local_only()
                .unwrap()
                .precompile(include_bytes!(
                    "../../sandbox/tests/fixtures/describe-http.wasm"
                ))
                .unwrap(),
            config,
            pace_key: "local/describe-http".into(),
            guards: None,
        };
        let case = json!({
            "tool":"get", "args":{"urls":[]}, "expect":{"data":[]},
            "exchanges":[{"request":{"method":"GET", "host":"describe.invalid", "path":"/"}, "reply":{"status":200, "body":"ok"}}]
        });
        assert_eq!(
            package.run(case).await.unwrap_err(),
            "load: [http_host_not_allowed] describe.invalid has no loopback fixture endpoint"
        );
    }

    #[test]
    fn sandbox_outcomes_require_manifest_capabilities() {
        use aomi_sandbox::bindings::aomi::package::types::{EvmTypedData, NextCall, PreparedTx};
        let staged = |stage| {
            let tx = |stage| PreparedTx {
                stage,
                args: "{}".into(),
                evidence: None,
                follow_up: None,
            };
            Outcome::Prepared(PreparedReply {
                txs: vec![tx(StageKind::EvmStageTx), tx(stage)],
                // An undeclared second leg is refused before the host reads the summary.
                summary: "invalid JSON".into(),
                failure_rules: vec![],
            })
        };
        let capabilities = Capabilities {
            transactions: vec![aomi_sandbox::Family::Evm],
            ..Default::default()
        };
        let sign = Outcome::Sign(SignReply {
            request: SignRequest::EvmTypedData(EvmTypedData {
                description: "Sign order".into(),
                typed_data: json!({"primaryType":"Order", "domain":{"name":"Venue"}}).to_string(),
            }),
            summary: "{}".into(),
            then: NextCall {
                tool: "submit".into(),
                note: String::new(),
                state: "{}".into(),
                expires_at: None,
            },
        });
        for (outcome, code) in [
            (staged(StageKind::SvmStageIx), "prepared_not_declared"),
            (staged(StageKind::SvmStageTx), "prepared_not_declared"),
            (sign, "sign_not_declared"),
        ] {
            let output = CallOutput {
                result: Ok(outcome),
                records: vec![],
                trace: None,
            };
            let (actual, ..) = observe(Ok(output), &capabilities).unwrap();
            assert!(matches!(actual, Observed::Refused {code: actual, ..} if actual == code));
        }
    }

    #[test]
    fn svm_cluster_is_active_even_without_a_recorded_read() {
        let fixture = Fixture::from_value(json!({
            "tool":"deposit", "args":{}, "expect":{"data":{}},
            "svm_wallet":"wallet", "svm_cluster":"devnet",
            "svm_reads":[{"cluster":"mainnet-beta", "method":"getBalance", "params":[], "result":{}}]
        })).unwrap();
        let ctx = context(&fixture, fixture.chains(&fixture.replies()));
        assert!(
            matches!(&ctx.wallets[0].active_chain, Some(Chain::Svm(cluster)) if cluster == "devnet")
        );
        assert!(
            ctx.chains
                .iter()
                .any(|chain| matches!(chain, Chain::Svm(cluster) if cluster == "devnet"))
        );
    }

    #[test]
    fn a_chunked_body_is_joined() {
        assert_eq!(
            unchunk(b"3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n").unwrap(),
            b"abcde"
        );
    }
}
