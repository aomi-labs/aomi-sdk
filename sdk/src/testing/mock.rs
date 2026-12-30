//! The fixture-backed mock host: one tool call natively, every host import
//! answered from a [`Fixture`] with the sandbox's per-call checks.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Value, json};
use wstd::http::{HeaderName, HeaderValue, Uri};

use super::host::{self, Host, Outbound};
use crate::bindings::Guest;
use crate::bindings::aomi::package::chain::{ReadReply, View};
use crate::bindings::aomi::package::log::Level;
use crate::bindings::aomi::package::simulation as sim;
use crate::bindings::aomi::package::types::{
    ChainFamily, ContinuationData, HostError, ImageType, Outcome as WitOutcome, PreparedReply,
    SignReply, SignRequest, StageKind, Wallet, WalletKind,
};
use crate::fixture::{self, AgentChain, Exchanges, Fixture, Observed, Replies, Seen};
use crate::http::{HeaderMap, Response};
use crate::{Chain, Ctx, Error, err};

const RECORD_HEADER: &str = "aomi-record";
const HMAC_MESSAGE_CAP: usize = 64 * 1024;
const READ_REPLY_CAP: usize = 1024 * 1024;
const SIM_CALLS_CAP: usize = 16;
const SIM_READS_CAP: usize = 16;
const LOG_LINES: usize = 64;
const HTTP_REPLY_BYTES: usize = 8 * 1024 * 1024;
const RESULT_JSON: usize = 256 * 1024;
const CONTINUATION_STATE: usize = 16 * 1024;
const ATTACHMENTS: usize = 2;
const ATTACHMENT_BYTES: usize = 5 * 1024 * 1024;

const EVM_METHODS: [&str; 8] = [
    "eth_chainId",
    "eth_blockNumber",
    "eth_call",
    "eth_getBalance",
    "eth_getTransactionCount",
    "eth_getCode",
    "eth_getTransactionReceipt",
    "eth_getTransactionByHash",
];
const EVM_BLOCK_PARAM: [&str; 4] = [
    "eth_call",
    "eth_getBalance",
    "eth_getTransactionCount",
    "eth_getCode",
];
const EVM_NOT_STAGED: [&str; 2] = ["eth_getTransactionReceipt", "eth_getTransactionByHash"];
const SVM_METHODS: [&str; 11] = [
    "getMultipleAccounts",
    "getAccountInfo",
    "getBalance",
    "getTokenAccountsByOwner",
    "getSignaturesForAddress",
    "getTransaction",
    "getTokenLargestAccounts",
    "getTokenSupply",
    "getSlot",
    "getBlock",
    "getProgramAccounts",
];

/// The part of `aomi.yaml` (its `permissions`) the sandbox enforces per call.
#[derive(Clone, Debug, Deserialize)]
struct Manifest {
    wallet: Option<aomi_sandbox::WalletPolicy>,
    #[serde(default)]
    capabilities: aomi_sandbox::Capabilities,
    #[serde(default)]
    secrets: Vec<Slot>,
    #[serde(default)]
    network: Network,
    #[serde(default)]
    limits: LimitsToml,
}

#[derive(Clone, Debug, Deserialize)]
struct Slot {
    name: String,
    owner: Owner,
    #[serde(default)]
    hosts: Vec<String>,
    header: Option<String>,
    format: Option<String>,
    query: Option<String>,
    #[serde(default)]
    hmac: bool,
    #[serde(default)]
    encoding: Encoding,
    #[serde(default)]
    reveal: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Owner {
    Builder,
    Person,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Encoding {
    #[default]
    Utf8,
    Base64,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Network {
    #[serde(default)]
    hosts: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct LimitsToml {
    http_requests: Option<u32>,
    chain_reads: Option<u32>,
}

impl Manifest {
    fn read(dir: &Path) -> Result<Self, String> {
        let path = dir.join("aomi.yaml");
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let node =
            aomi_sandbox::yaml::load(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let sections = aomi_sandbox::PackageConfig::permission_fields(&node);
        let manifest: Self = serde_json::from_value(Value::Object(sections))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(policy) = &manifest.wallet {
            policy
                .validate()
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(manifest)
    }

    fn slot(&self, name: &str) -> Option<&Slot> {
        self.secrets.iter().find(|s| s.name == name)
    }
}

/// One fixture case of a package, ready to run natively.
#[derive(Clone, Debug)]
pub struct Case {
    dir: PathBuf,
    json: Value,
}

impl Case {
    /// Reads `path` (relative to `package_dir`, the crate holding `aomi.yaml`).
    pub fn load(package_dir: impl AsRef<Path>, path: impl AsRef<Path>) -> Result<Self, String> {
        let dir = package_dir.as_ref().to_path_buf();
        let file = dir.join(path.as_ref());
        let text =
            std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let json = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(Self { dir, json })
    }

    /// The case's JSON as written, for a test that varies it before running.
    pub fn json_mut(&mut self) -> &mut Value {
        &mut self.json
    }

    /// Runs the case through `P` (the type `package!` defines, `AomiPackage`)
    /// and judges it: every request, read and simulation used exactly as
    /// recorded, the exact outcome, and that outcome as the tool's
    /// `output_schema` declares it.
    pub fn run<P: Guest>(self) -> Result<(), String> {
        let fixture = Fixture::from_value(self.json)?;
        let manifest = Manifest::read(&self.dir)?;
        let mock = Rc::new(Mock::new(&fixture, manifest));
        let ctx = mock.ctx.clone();
        let (tool, args) = (fixture.tool.clone(), fixture.args.to_string());
        let host: Rc<dyn Host> = mock.clone();
        let result = host::with_host(host, || {
            catch_unwind(AssertUnwindSafe(|| P::call_tool(tool, args, ctx)))
        });
        let state = mock.state.borrow();
        let observed = state.observe(result);
        // A refused call keeps no trace; on a package error the SDK never sets one.
        let traced = match observed {
            Observed::Refused { .. } => None,
            _ => state.traced(),
        };
        fixture::verdict(
            &fixture.expect,
            &observed,
            fixture.trace.as_ref(),
            traced.as_ref(),
            &state.replies,
            &state.exchanges,
            state.records,
        )?;
        match P::describe().tools.iter().find(|t| t.name == fixture.tool) {
            Some(tool) => fixture::check_output(&tool.schema, &observed),
            None => Ok(()),
        }
    }
}

/// Runs every `*.json` case in `dir` (relative to `package_dir`) through `P`;
/// `Err` lists each failing case. A JSON file without `tool` and `expect` is
/// other test data and is skipped. Returns how many cases ran.
pub fn run_dir<P: Guest>(
    package_dir: impl AsRef<Path>,
    dir: impl AsRef<Path>,
) -> Result<usize, String> {
    let package_dir = package_dir.as_ref();
    let full = package_dir.join(dir.as_ref());
    let mut files: Vec<PathBuf> = std::fs::read_dir(&full)
        .map_err(|e| format!("{}: {e}", full.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!("{}: no *.json fixtures", full.display()));
    }
    let mut cases = 0;
    let mut failures = Vec::new();
    for file in &files {
        let relative = file.strip_prefix(package_dir).unwrap_or(file);
        let outcome = Case::load(package_dir, relative).and_then(|case| {
            if case.json.get("tool").is_none() || case.json.get("expect").is_none() {
                return Ok(());
            }
            cases += 1;
            case.run::<P>()
        });
        if let Err(e) = outcome {
            failures.push(format!("{}: {e}", relative.display()));
        }
    }
    if failures.is_empty() {
        Ok(cases)
    } else {
        Err(format!(
            "{} of {cases} fixtures failed:\n{}",
            failures.len(),
            failures.join("\n")
        ))
    }
}

struct Mock {
    ctx: Ctx,
    state: RefCell<State>,
}

struct State {
    manifest: Manifest,
    allowed: Vec<String>,
    secrets: BTreeMap<String, String>,
    ctx: Ctx,
    replies: Replies,
    exchanges: Exchanges,
    records: usize,
    reply_bytes: usize,
    requests: u32,
    chain_reads: u32,
    simulations: u32,
    logs: usize,
    failure: Option<HostError>,
    revealed: Vec<String>,
    signed_tx: Option<String>,
    /// Every secret value the call fetched, for the trace's redaction.
    accessed: BTreeSet<String>,
    trace: Option<aomi_sandbox::trace::Summary>,
}

impl Mock {
    fn new(fixture: &Fixture, manifest: Manifest) -> Self {
        let replies = fixture.replies();
        let wallets = [
            (
                ChainFamily::Svm,
                &fixture.svm_wallet,
                fixture.svm_cluster.clone().map(Chain::Svm),
            ),
            (ChainFamily::Evm, &fixture.evm_wallet, None),
        ]
        .into_iter()
        .filter_map(|(family, address, active_chain)| {
            Some(Wallet {
                family,
                address: address.clone()?,
                kind: WalletKind::Browser,
                active_chain,
                operating_address: None,
            })
        })
        .collect();
        let ctx = Ctx {
            call_id: "call-1".into(),
            thread_id: "thread-1".into(),
            // Person slots resolve only for a signed-in account.
            account_id: Some("account-1".into()),
            agent_id: "aomi/main".into(),
            wallets,
            chains: fixture
                .chains(&replies)
                .into_iter()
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
        };
        let allowed = manifest
            .network
            .hosts
            .iter()
            .filter(|host| !fixture.unlisted.contains(host))
            .cloned()
            .collect();
        Self {
            ctx: ctx.clone(),
            state: RefCell::new(State {
                manifest,
                allowed,
                secrets: fixture.secrets.clone(),
                ctx,
                replies,
                exchanges: fixture.exchanges(),
                records: 0,
                reply_bytes: 0,
                requests: 0,
                chain_reads: 0,
                simulations: 0,
                logs: 0,
                failure: None,
                revealed: Vec::new(),
                signed_tx: fixture
                    .continuation
                    .as_ref()
                    .and_then(|c| c.signed_tx.clone()),
                accessed: BTreeSet::new(),
                trace: None,
            }),
        }
    }
}

fn host_error(code: &str, message: impl Into<String>) -> HostError {
    HostError {
        code: code.into(),
        message: message.into(),
    }
}

impl State {
    /// Records a refusal as the call's failure (the first one wins) and
    /// returns it for the package.
    fn refuse(&mut self, error: HostError) -> HostError {
        self.failure.get_or_insert_with(|| error.clone());
        error
    }

    /// Hands a host error to the package; every code but `chain_read_failed`
    /// also fails the call.
    fn answer<T>(&mut self, result: Result<T, HostError>) -> Result<T, HostError> {
        result.map_err(|e| {
            if e.code == "chain_read_failed" {
                e
            } else {
                self.refuse(e)
            }
        })
    }

    fn redact(&self, text: &str) -> String {
        self.revealed.iter().fold(text.to_owned(), |text, value| {
            text.replace(value.as_str(), "[redacted]")
        })
    }

    fn secret(&mut self, name: &str) -> Option<String> {
        let slot = self.manifest.slot(name)?;
        if slot.owner == Owner::Person && (self.ctx.account_id.is_none() || self.ctx.public) {
            return None;
        }
        let value = self.secrets.get(name).filter(|v| !v.is_empty()).cloned()?;
        self.accessed.insert(value.clone());
        Some(value)
    }

    /// The summary as the sandbox hands it over: bounded, and redacted against every secret
    /// the call fetched.
    fn traced(&self) -> Option<aomi_sandbox::trace::Summary> {
        let clean = aomi_sandbox::trace::redactor(self.accessed.iter().cloned().collect());
        self.trace.clone().map(|summary| summary.bounded(clean))
    }

    fn in_scope(&self, chain: &Chain) -> bool {
        self.ctx
            .chains
            .iter()
            .any(|allowed| match (allowed, chain) {
                (Chain::Evm(a), Chain::Evm(b)) => a == b,
                (Chain::Svm(a), Chain::Svm(b)) => a == b,
                _ => false,
            })
    }

    fn count_read(&mut self) -> Result<(), HostError> {
        let limit = self.manifest.limits.chain_reads.map_or(32, |n| n.min(128));
        if self.chain_reads >= limit {
            return Err(host_error(
                "chain_read_limit",
                format!("more than {limit} chain reads"),
            ));
        }
        self.chain_reads += 1;
        Ok(())
    }

    fn params(params: &str) -> Result<Value, HostError> {
        match serde_json::from_str(params) {
            Ok(params @ Value::Array(_)) => Ok(params),
            _ => Err(host_error(
                "chain_read_failed",
                "params must be a JSON array",
            )),
        }
    }

    fn reply(reply: Result<fixture::ReadReply, String>) -> Result<ReadReply, HostError> {
        let reply = reply.map_err(|message| host_error("chain_read_failed", message))?;
        if reply.result.len() > READ_REPLY_CAP {
            return Err(host_error(
                "chain_read_limit",
                format!("the reply is above {READ_REPLY_CAP} bytes"),
            ));
        }
        Ok(ReadReply {
            result: reply.result,
            at: reply.at,
        })
    }

    fn evm_read(
        &mut self,
        chain_id: u64,
        view: &View,
        method: &str,
        params: &str,
    ) -> Result<ReadReply, HostError> {
        if !EVM_METHODS.contains(&method) {
            return Err(host_error(
                "chain_method_not_allowed",
                format!("{method} is not an allowed EVM read"),
            ));
        }
        if !self.in_scope(&Chain::Evm(chain_id)) {
            return Err(host_error(
                "chain_not_allowed",
                format!("chain {chain_id} is not one of this agent's chains"),
            ));
        }
        if matches!(view, View::Staged(_)) && EVM_NOT_STAGED.contains(&method) {
            return Err(host_error(
                "view_unsupported",
                format!("{method} cannot read a staged view"),
            ));
        }
        let params = Self::params(params)?;
        if EVM_BLOCK_PARAM.contains(&method) && params.get(1).is_some_and(|tag| tag != "latest") {
            return Err(host_error(
                "view_unsupported",
                format!("{method}: the view picks the block; pass \"latest\" or nothing"),
            ));
        }
        self.count_read()?;
        let view = match view {
            View::Latest => fixture::View::Latest,
            View::Block(n) => fixture::View::Block(*n),
            View::Staged(ids) => fixture::View::Staged(ids.clone()),
        };
        Self::reply(self.replies.evm_read(chain_id, &view, method, &params))
    }

    fn svm_read(
        &mut self,
        cluster: &str,
        method: &str,
        params: &str,
    ) -> Result<ReadReply, HostError> {
        if !SVM_METHODS.contains(&method) {
            return Err(host_error(
                "chain_method_not_allowed",
                format!("{method} is not an allowed Solana read"),
            ));
        }
        if !self.in_scope(&Chain::Svm(cluster.to_owned())) {
            return Err(host_error(
                "chain_not_allowed",
                format!("cluster {cluster} is not one of this agent's chains"),
            ));
        }
        let params = Self::params(params)?;
        self.count_read()?;
        Self::reply(self.replies.svm_read(cluster, method, &params))
    }

    fn simulate(&mut self, request: &sim::SimRequest) -> Result<sim::SimResult, HostError> {
        if !self.in_scope(&Chain::Evm(request.chain_id)) {
            return Err(host_error(
                "chain_not_allowed",
                format!(
                    "chain {} is not one of this agent's chains",
                    request.chain_id
                ),
            ));
        }
        let sender_in_scope = self.ctx.wallets.iter().any(|wallet| {
            matches!(wallet.family, ChainFamily::Evm)
                && wallet.address.eq_ignore_ascii_case(&request.from)
        });
        if !sender_in_scope {
            return Err(host_error(
                "chain_not_allowed",
                format!("sender {} is not an EVM wallet in scope", request.from),
            ));
        }
        if request.calls.len() > SIM_CALLS_CAP || request.reads.len() > SIM_READS_CAP {
            return Err(host_error(
                "chain_read_limit",
                format!(
                    "a simulation takes at most {SIM_CALLS_CAP} calls and {SIM_READS_CAP} reads"
                ),
            ));
        }
        if self.simulations >= 4 {
            return Err(host_error("chain_read_limit", "more than 4 simulations"));
        }
        self.simulations += 1;
        let call = |c: &sim::SimCall| fixture::SimCall {
            to: c.to.clone(),
            data: fixture::hex(&c.data),
            value: c.value.clone(),
        };
        let spec = fixture::SimRequest {
            chain_id: request.chain_id,
            from: request.from.clone(),
            prefix: request.prefix.clone(),
            calls: request.calls.iter().map(call).collect(),
            reads: request
                .reads
                .iter()
                .map(|read| match read {
                    sim::SimRead::Call(c) => fixture::SimRead::Call(call(c)),
                    sim::SimRead::Balance(a) => fixture::SimRead::Balance(a.clone()),
                })
                .collect(),
        };
        self.replies
            .simulate(&spec)
            .and_then(|result| sim_result(&result))
            .map_err(|message| host_error("chain_read_failed", message))
    }

    fn hmac(&mut self, name: &str, message: &[u8]) -> Result<Vec<u8>, HostError> {
        let missing = |why: &str| host_error("secret_missing", format!("{name} {why}"));
        let encoding = self
            .manifest
            .slot(name)
            .filter(|slot| slot.hmac)
            .ok_or_else(|| missing("is not a declared hmac slot"))?
            .encoding;
        if message.len() > HMAC_MESSAGE_CAP {
            return Err(host_error(
                "package_trap",
                format!("hmac message is above {HMAC_MESSAGE_CAP} bytes"),
            ));
        }
        let value = self.secret(name).ok_or_else(|| missing("has no value"))?;
        let key = match encoding {
            Encoding::Utf8 => value.into_bytes(),
            Encoding::Base64 => base64::engine::general_purpose::STANDARD
                .decode(value)
                .map_err(|_| missing("is not valid base64"))?,
        };
        Ok(fixture::hmac_sha256(&key, message))
    }

    fn reveal(&mut self, name: &str) -> Result<String, HostError> {
        let slot = self.manifest.slot(name).ok_or_else(|| {
            host_error("secret_missing", format!("{name} is not a declared slot"))
        })?;
        if slot.owner != Owner::Builder || !slot.reveal {
            return Err(host_error(
                "secret_not_revealable",
                format!("{name} is not a builder slot with reveal = true"),
            ));
        }
        let value = self
            .secret(name)
            .ok_or_else(|| host_error("secret_missing", format!("{name} has no value")))?;
        self.revealed.push(value.clone());
        Ok(value)
    }

    /// The sandbox's egress for one request: allowlist, injection, the
    /// recorded reply, its record number and the redirect refusal.
    fn http(&mut self, request: Outbound) -> Result<Response, Error> {
        let refused = |state: &mut Self, code: &str, message: String| {
            let e = state.refuse(host_error(code, message));
            err("http_failed", format!("[{}] {}", e.code, e.message))
        };
        self.requests += 1;
        let limit = self.manifest.limits.http_requests.map_or(16, |n| n.min(64));
        if self.requests > limit {
            return Err(refused(
                self,
                "http_limit",
                format!("more than {limit} HTTP requests"),
            ));
        }
        let uri: Uri = request
            .url
            .parse()
            .map_err(|e| err("http_invalid_request", format!("{e}")))?;
        let host = uri.host().unwrap_or_default().to_owned();
        if uri.scheme_str() != Some("https")
            || uri.port_u16().is_some_and(|port| port != 443)
            || !self.allowed.contains(&host)
        {
            let authority = uri.authority().map_or("", |a| a.as_str()).to_owned();
            return Err(refused(
                self,
                "http_host_not_allowed",
                format!("{authority} is not an allowed HTTPS host"),
            ));
        }
        let path = match uri.path() {
            "" => "/".to_owned(),
            p => p.to_owned(),
        };
        let mut raw_query = uri.query().unwrap_or_default().to_owned();
        let mut headers: Vec<(String, String)> = request
            .headers
            .into_iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value))
            .filter(|(name, _)| name != RECORD_HEADER)
            .collect();
        let slots: Vec<Slot> = self
            .manifest
            .secrets
            .iter()
            .filter(|s| s.hosts.contains(&host))
            .cloned()
            .collect();
        for slot in slots {
            let Some(value) = self.secret(&slot.name) else {
                continue;
            };
            if let Some(header) = &slot.header {
                let text = slot
                    .format
                    .as_deref()
                    .map_or(value.clone(), |f| f.replace("{}", &value));
                let name = header.to_ascii_lowercase();
                headers.retain(|(n, _)| *n != name);
                headers.push((name, text));
            } else if let Some(key) = &slot.query {
                let pair = serde_urlencoded::to_string([(key.as_str(), value.as_str())])
                    .map_err(|e| err("http_failed", e.to_string()))?;
                if !raw_query.is_empty() {
                    raw_query.push('&');
                }
                raw_query.push_str(&pair);
            }
        }
        headers.push(("host".into(), host.clone()));
        if !request.body.is_empty() {
            headers.push(("content-length".into(), request.body.len().to_string()));
        }
        let seen = Seen {
            method: request.method,
            host: host.clone(),
            path,
            raw_query,
            headers: headers.into_iter().collect(),
            body: request.body,
        };
        let (status, reply_headers, body) = match self.exchanges.answer(&seen) {
            Some(reply) => (reply.status, reply.headers.clone(), reply.body_bytes()),
            None => (501, BTreeMap::new(), Vec::new()),
        };
        self.reply_bytes += body.len();
        if self.reply_bytes > HTTP_REPLY_BYTES {
            return Err(refused(
                self,
                "http_limit",
                format!("HTTP replies passed {HTTP_REPLY_BYTES} bytes"),
            ));
        }
        let seq = self.records;
        self.records += 1;
        if (300..400).contains(&status) {
            return Err(refused(
                self,
                "http_redirect_refused",
                format!("{host} answered {status}; redirects are not followed"),
            ));
        }
        let mut map = HeaderMap::new();
        let invalid = |what: &str| err("http_failed", format!("fixture reply {what} is invalid"));
        for (name, value) in reply_headers
            .iter()
            .map(|(n, v)| (n.clone(), v.clone()))
            .chain([
                ("content-length".to_owned(), body.len().to_string()),
                (RECORD_HEADER.to_owned(), seq.to_string()),
            ])
        {
            let name = HeaderName::from_bytes(name.to_ascii_lowercase().as_bytes())
                .map_err(|_| invalid("header name"))?;
            let value = HeaderValue::from_str(&value).map_err(|_| invalid("header value"))?;
            map.insert(name, value);
        }
        Ok(Response {
            status,
            headers: map,
            body,
        })
    }

    /// The call's result as a fixture expectation sees it: a recorded refusal
    /// wins, then a panic (the sandbox's trap), then the result caps.
    fn observe(&self, result: std::thread::Result<Result<WitOutcome, crate::Error>>) -> Observed {
        let refused = |e: &HostError| Observed::Refused {
            code: e.code.clone(),
            message: self.redact(&e.message),
        };
        if let Some(e) = &self.failure {
            return refused(e);
        }
        match result {
            Err(panic) => {
                let message = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_else(|| "the package panicked".into());
                refused(&host_error("package_trap", message))
            }
            Ok(Err(e)) => Observed::Error {
                code: e.code,
                message: self.redact(&e.message),
            },
            Ok(Ok(outcome)) => match check(&outcome).and_then(|()| {
                check_capabilities(&outcome, &self.manifest.capabilities)
                    .map_err(|e| host_error(e.code.as_str(), e.message))?;
                observe(&outcome)
            }) {
                Ok(observed) => observed,
                Err(e) => refused(&e),
            },
        }
    }
}

impl Host for Mock {
    fn evm_read(
        &self,
        chain_id: u64,
        view: &View,
        method: &str,
        params: &str,
    ) -> Result<ReadReply, HostError> {
        let mut state = self.state.borrow_mut();
        let result = state.evm_read(chain_id, view, method, params);
        state.answer(result)
    }

    fn svm_read(&self, cluster: &str, method: &str, params: &str) -> Result<ReadReply, HostError> {
        let mut state = self.state.borrow_mut();
        let result = state.svm_read(cluster, method, params);
        state.answer(result)
    }

    fn simulate(&self, request: &sim::SimRequest) -> Result<sim::SimResult, HostError> {
        let mut state = self.state.borrow_mut();
        let result = state.simulate(request);
        state.answer(result)
    }

    fn has_secret(&self, slot: &str) -> bool {
        self.state.borrow_mut().secret(slot).is_some()
    }

    fn hmac_sha256(&self, slot: &str, message: &[u8]) -> Result<Vec<u8>, HostError> {
        let mut state = self.state.borrow_mut();
        let result = state.hmac(slot, message);
        state.answer(result)
    }

    fn reveal(&self, slot: &str) -> Result<String, HostError> {
        let mut state = self.state.borrow_mut();
        let result = state.reveal(slot);
        state.answer(result)
    }

    fn http(&self, request: Outbound) -> Result<Response, Error> {
        self.state.borrow_mut().http(request)
    }

    fn log(&self, level: Level, message: &str) {
        let mut state = self.state.borrow_mut();
        if state.logs >= LOG_LINES {
            return;
        }
        state.logs += 1;
        eprintln!("[{level:?}] {}", state.redact(message));
    }

    fn managed_wallet(
        &self,
        reason: crate::Purpose,
        _: &str,
        _: Option<String>,
        _: String,
    ) -> Result<Option<crate::Binding>, HostError> {
        let mut state = self.state.borrow_mut();
        let result = match (&state.manifest.wallet, reason) {
            (None, _) => Err(host_error("sign_not_declared", "no wallet declared")),
            (Some(_), crate::Purpose::Lookup) => Ok(None),
            _ => Err(host_error(
                "sign_not_declared",
                "managed wallet unavailable",
            )),
        };
        state.answer(result)
    }

    fn service_request(&self, _: &str) -> Result<String, HostError> {
        Err(self
            .state
            .borrow_mut()
            .refuse(host_error("sign_not_declared", "no service context")))
    }

    fn signed_transaction(&self) -> Result<Option<String>, HostError> {
        let mut state = self.state.borrow_mut();
        if state.ctx.continuation.is_none() {
            return Err(state.refuse(host_error(
                "continuation_invalid",
                "this call has no continuation",
            )));
        }
        Ok(state.signed_tx.clone())
    }

    fn trace(&self, summary: &crate::bindings::aomi::package::trace::Summary) {
        self.state.borrow_mut().trace = Some(summary_json(summary));
    }
}

/// The summary in the form the sandbox returns and a fixture's `trace` is written in.
fn summary_json(
    s: &crate::bindings::aomi::package::trace::Summary,
) -> aomi_sandbox::trace::Summary {
    use crate::bindings::aomi::package::trace as wit;
    use aomi_sandbox::trace::{
        AddressTag, CountTag, Detail, MarketTag, Quoted, State, Summary, Tag, TextTag, TokenRef,
    };
    let token = |t: &wit::TokenRef| TokenRef {
        chain: t.chain.clone(),
        query: t.query.clone(),
    };
    let tag = |tag: &wit::Tag| match tag {
        wit::Tag::Chain(chain) => Tag::Chain(chain.clone()),
        wit::Tag::Token(t) => Tag::Token(token(t)),
        wit::Tag::Quoted(q) => Tag::Quoted(Quoted {
            token: token(&q.token),
            amount: q.amount.clone(),
            reported: q.reported,
        }),
        wit::Tag::Text(t) => Tag::Text(TextTag {
            glyph: t.glyph.clone(),
            text: t.text.clone(),
        }),
        wit::Tag::Market(m) => Tag::Market(MarketTag {
            name: m.name.clone(),
            side: m.side.clone(),
            size: m.size.clone(),
        }),
        wit::Tag::Count(c) => Tag::Count(CountTag {
            n: c.n,
            noun: c.noun.clone(),
        }),
        wit::Tag::Address(a) => Tag::Address(AddressTag {
            chain: a.chain.clone(),
            address: a.address.clone(),
        }),
        wit::Tag::Status(state) => Tag::Status(match state {
            wit::State::Pending => State::Pending,
            wit::State::Open => State::Open,
            wit::State::Partial => State::Partial,
            wit::State::Filled => State::Filled,
            wit::State::Delivered => State::Delivered,
            wit::State::Canceled => State::Canceled,
            wit::State::Failed => State::Failed,
            wit::State::Sandbox => State::Sandbox,
        }),
    };
    Summary {
        glyph: s.glyph.clone(),
        tags: s.tags.iter().map(tag).collect(),
        details: (s.details.iter())
            .map(|d| Detail {
                label: d.label.clone(),
                value: d.value.clone(),
            })
            .collect(),
    }
}

/// A recorded simulation result as the WIT record.
fn sim_result(result: &fixture::SimResult) -> Result<sim::SimResult, String> {
    let calls = result
        .calls
        .iter()
        .map(|call| {
            Ok(sim::SimOutcome {
                status: match call.status {
                    fixture::SimStatus::Succeeded => sim::SimStatus::Succeeded,
                    fixture::SimStatus::Reverted => sim::SimStatus::Reverted,
                    fixture::SimStatus::Halted => sim::SimStatus::Halted,
                    fixture::SimStatus::Failed => sim::SimStatus::Failed,
                },
                return_data: fixture::unhex(&call.return_data)?,
                gas_used: call.gas_used,
                logs: call
                    .logs
                    .iter()
                    .map(|log| {
                        Ok(sim::SimLog {
                            address: log.address.clone(),
                            topics: log
                                .topics
                                .iter()
                                .map(|t| fixture::unhex(t))
                                .collect::<Result<_, _>>()?,
                            data: fixture::unhex(&log.data)?,
                        })
                    })
                    .collect::<Result<_, String>>()?,
            })
        })
        .collect::<Result<_, String>>()?;
    let reads = result
        .reads
        .iter()
        .map(|read| match read {
            fixture::SimReadResult::Ok(data) => fixture::unhex(data).map(Ok),
            fixture::SimReadResult::Err(text) => Ok(Err(text.clone())),
        })
        .collect::<Result<_, String>>()?;
    Ok(sim::SimResult {
        block: result.block,
        block_hash: result.block_hash.clone(),
        calls,
        reads,
    })
}

fn check_capabilities(
    outcome: &WitOutcome,
    capabilities: &aomi_sandbox::Capabilities,
) -> Result<(), aomi_sandbox::Error> {
    use aomi_sandbox::{Family, RequestedSignature};
    match outcome {
        WitOutcome::Prepared(reply) => {
            for (i, tx) in reply.txs.iter().enumerate() {
                let family = match tx.stage {
                    StageKind::EvmStageTx => Family::Evm,
                    StageKind::SvmStageIx | StageKind::SvmStageTx => Family::Svm,
                };
                capabilities.check_transaction(family, i + 1)?;
            }
            Ok(())
        }
        WitOutcome::Sign(reply) => {
            let (request, description) = match &reply.request {
                SignRequest::EvmTypedData(r) => (
                    RequestedSignature::EvmTypedData(&r.typed_data),
                    &r.description,
                ),
                SignRequest::EvmPersonal(r) => (RequestedSignature::EvmMessage, &r.description),
                SignRequest::SvmMessage(r) => (RequestedSignature::SvmMessage, &r.description),
            };
            capabilities.check_signature(request, description)
        }
        WitOutcome::Data(_) => Ok(()),
    }
}

/// The sandbox's result caps (CONTRACT §9): JSON size, continuation state and
/// attachments.
fn check(outcome: &WitOutcome) -> Result<(), HostError> {
    if let WitOutcome::Sign(reply) = outcome
        && reply.then.state.len() > CONTINUATION_STATE
    {
        return Err(host_error(
            "result_too_large",
            format!("continuation state is above {CONTINUATION_STATE} bytes"),
        ));
    }
    let json = size(outcome);
    if json > RESULT_JSON {
        return Err(host_error(
            "result_too_large",
            format!("the result is {json} bytes; the limit is {RESULT_JSON}"),
        ));
    }
    if let WitOutcome::Data(reply) = outcome {
        let invalid = |message: String| Err(host_error("attachment_invalid", message));
        if reply.attachments.len() > ATTACHMENTS {
            return invalid(format!("more than {ATTACHMENTS} attachments"));
        }
        for (i, attachment) in reply.attachments.iter().enumerate() {
            if attachment.bytes.len() > ATTACHMENT_BYTES {
                return invalid(format!("attachment {i} is above {ATTACHMENT_BYTES} bytes"));
            }
            let magic = match attachment.kind {
                ImageType::Png => attachment.bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
                ImageType::Jpeg => attachment.bytes.starts_with(b"\xff\xd8\xff"),
            };
            if !magic {
                return invalid(format!("attachment {i} is not a {:?}", attachment.kind));
            }
            if attachment
                .caption
                .as_ref()
                .is_some_and(|c| c.chars().count() > 1024)
            {
                return invalid(format!("attachment {i} caption is above 1024 characters"));
            }
        }
    }
    Ok(())
}

/// Bytes of every string, JSON and byte field except attachments.
fn size(outcome: &WitOutcome) -> usize {
    let opt = |text: &Option<String>| text.as_deref().map_or(0, str::len);
    match outcome {
        WitOutcome::Data(reply) => reply.value.len(),
        WitOutcome::Prepared(reply) => {
            let txs = reply.txs.iter().map(|tx| {
                tx.args.len()
                    + tx.follow_up
                        .as_ref()
                        .map_or(0, |f| f.tool.len() + f.note.len() + f.data.len())
            });
            let rules = reply.failure_rules.iter().map(|rule| {
                rule.any_of.iter().map(String::len).sum::<usize>()
                    + rule.classification.len()
                    + rule.advice.len()
            });
            reply.summary.len() + txs.sum::<usize>() + rules.sum::<usize>()
        }
        WitOutcome::Sign(reply) => {
            let request = match &reply.request {
                SignRequest::EvmTypedData(r) => r.typed_data.len() + r.description.len(),
                SignRequest::EvmPersonal(r) => {
                    let d = &r.domain;
                    r.message.len()
                        + r.description.len()
                        + d.app.len()
                        + opt(&d.verifying_contract)
                        + opt(&d.purpose)
                        + opt(&r.request_kind)
                }
                SignRequest::SvmMessage(r) => {
                    let d = &r.domain;
                    r.message.len()
                        + r.description.len()
                        + d.app.len()
                        + opt(&d.cluster)
                        + opt(&d.program_id)
                        + opt(&d.nonce)
                        + opt(&d.purpose)
                        + opt(&r.kind)
                }
            };
            let then = &reply.then;
            reply.summary.len() + request + then.tool.len() + then.note.len() + then.state.len()
        }
    }
}

/// The outcome in the JSON form fixture expectations are written in. JSON the
/// guest returned that does not parse is a trap, as in the sandbox runner.
fn observe(outcome: &WitOutcome) -> Result<Observed, HostError> {
    let parse = |text: &str| {
        serde_json::from_str::<Value>(text).map_err(|e| {
            host_error(
                "package_trap",
                format!("the outcome holds invalid JSON: {e}"),
            )
        })
    };
    Ok(match outcome {
        WitOutcome::Data(reply) => Observed::Data(parse(&reply.value)?),
        WitOutcome::Prepared(reply) => Observed::Prepared(prepared(reply, parse)?),
        WitOutcome::Sign(reply) => Observed::Sign(sign(reply, parse)?),
    })
}

fn prepared(
    reply: &PreparedReply,
    parse: impl Fn(&str) -> Result<Value, HostError>,
) -> Result<Value, HostError> {
    let txs = reply
        .txs
        .iter()
        .map(|tx| {
            let mut value = json!({
                "stage": match tx.stage {
                    StageKind::EvmStageTx => "evm-stage-tx",
                    StageKind::SvmStageIx => "svm-stage-ix",
                    StageKind::SvmStageTx => "svm-stage-tx",
                },
                "args": parse(&tx.args)?,
            });
            if let Some(record) = tx.evidence {
                value["evidence"] = record.into();
            }
            if let Some(f) = &tx.follow_up {
                value["follow_up"] = json!({
                    "tool": f.tool,
                    "note": f.note,
                    "data": parse(&f.data)?,
                });
            }
            Ok(value)
        })
        .collect::<Result<Vec<_>, HostError>>()?;
    Ok(json!({ "summary": parse(&reply.summary)?, "txs": txs }))
}

fn sign(
    reply: &SignReply,
    parse: impl Fn(&str) -> Result<Value, HostError>,
) -> Result<Value, HostError> {
    let request = match &reply.request {
        SignRequest::EvmTypedData(r) => json!({
            "typed_data": parse(&r.typed_data)?,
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
        "state": parse(&reply.then.state)?,
    });
    if let Some(at) = reply.then.expires_at {
        then["expires_at"] = at.into();
    }
    Ok(json!({
        "summary": parse(&reply.summary)?,
        "request": request,
        "then": then,
    }))
}

#[cfg(test)]
mod tests;
