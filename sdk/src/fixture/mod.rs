//! The package fixture format, version 1 (feature `fixture`).
//!
//! A fixture file (`packages/<name>/fixtures/<case>.json`) is one tool call:
//! the arguments, the HTTP exchanges, chain reads and simulations it must make
//! with their recorded replies, and its exact outcome. The same file runs two
//! ways: natively under `cargo test` through [`crate::testing`], and as the
//! compiled component in the real sandbox (`aomi build test`). Both read it
//! with these types and judge it with [`Replies`], [`Exchanges`],
//! [`verdict`] and [`check_output`], so the two runs agree on what a case means.
//!
//! Matching is strict. Each recorded reply answers one call and is consumed by
//! it; a call no unused reply matches, or a reply left unused, fails the case.
//! Replies are keyed, not ordered. The JSON Schema is [`schema`]; the copy in
//! `sdk/schema/fixture-v1.schema.json` is checked against it.
//!
//! ```json
//! {
//!   "tool": "prices",
//!   "args": { "tokens": ["ETH"] },
//!   "exchanges": [{
//!     "request": { "method": "GET", "host": "coins.llama.fi",
//!                  "path": "/prices/current/coingecko:ethereum" },
//!     "reply": { "status": 500, "body": "Internal Server Error" }
//!   }],
//!   "expect": { "error": "upstream_status" }
//! }
//! ```

mod chain;
mod http;

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use aomi_sandbox::trace::Summary;
use aomi_sandbox::{output_schema_error, split_tool_schema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use chain::{
    AgentChain, EvmRead, ReadReply, Replies, SimCall, SimLog, SimOutcome, SimRead, SimReadResult,
    SimRequest, SimResult, SimStatus, Simulation, SvmRead, View,
};
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
pub(crate) use http::hmac as hmac_sha256;
pub use http::{Exchange, Exchanges, Reply, Request, Seen};

/// The newest format version this SDK reads. A file without `version` is 1.
pub const VERSION: u32 = 1;

/// One case: a tool call, what it must ask of the host, and its outcome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Aomi package fixture (format 1)")]
pub struct Fixture {
    /// A JSON Schema reference for editors; not read.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// The format version; absent means 1.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub version: u32,
    /// The short tool name.
    pub tool: String,
    pub args: Value,
    /// Dummy secret slot values the host supplies, by slot name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secrets: BTreeMap<String, String>,
    /// SVM wallet address in the call's scope, when the tool needs one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svm_wallet: Option<String>,
    /// The SVM wallet's active cluster, also included in the agent's chains.
    /// Without it, staged instruction checks that depend on the cluster defer to the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svm_cluster: Option<String>,
    /// EVM wallet address in the call's scope, when the tool needs one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evm_wallet: Option<String>,
    /// Recorded EVM chain reads, matched on chain, view, method and exact
    /// params; each answers one call. Every chain named here (and in
    /// `svm_reads` and `simulations`) is one of the agent's chains for the case.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evm_reads: Vec<EvmRead>,
    /// Recorded SVM reads, matched on cluster, method and exact params.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub svm_reads: Vec<SvmRead>,
    /// Recorded `simulation.run` results, each matched on its whole request.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub simulations: Vec<Simulation>,
    /// The continuation the host resolved, for a tool that declared `continuation`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<Continuation>,
    /// Hosts taken off the package's allowlist for this case.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unlisted: Vec<String>,
    /// Expected requests with their recorded replies, matched in any order;
    /// each answers once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exchanges: Vec<Exchange>,
    pub expect: Expect,
    /// The trace summary the call sets with its outcome (`aomi:package@1.2.0`), as the
    /// host keeps it (8 tags, 16 details, strings cut to 256 bytes). Absent: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<Summary>,
}

fn one() -> u32 {
    1
}

fn is_one(version: &u32) -> bool {
    *version == 1
}

/// The call's `ctx.continuation`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Continuation {
    pub commit_id: String,
    /// The package's state from the follow-up's `data`.
    pub state: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    /// A confirmed signature request's signature (EVM 0x hex).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    pub commit_state: String,
    /// The staged transaction the follow-up belongs to, for a batch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_tx_id: Option<String>,
    /// A venue-broadcast commit's signed transaction payload (base64 for SVM,
    /// 0x hex for EVM) when awaiting broadcast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_tx: Option<String>,
}

/// The call's expected result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Expect {
    /// A `data` outcome with exactly this value.
    Data(Value),
    /// A `prepared` outcome: `{summary, txs: [{stage, args, evidence, follow_up}]}`,
    /// `stage` being the WIT name (`evm-stage-tx`), and `evidence` and
    /// `follow_up` (`{tool, note, data}`) omitted when absent.
    Prepared(Value),
    /// A `sign` outcome: `{summary, request, then: {tool, note, state}}`;
    /// `request` is `{typed_data, description}`, `{personal, description,
    /// domain, request_kind}` or `{svm_message, description, domain, kind}`,
    /// and `then.expires_at` is omitted when absent.
    Sign(Value),
    /// The package's own error with this code.
    Error(String),
    /// A host refusal with this code (CONTRACT §9).
    Refused(String),
}

/// What a call produced, in the JSON form [`Expect`] is written in. Each host
/// builds it from its own WIT types.
#[derive(Clone, Debug, PartialEq)]
pub enum Observed {
    Data(Value),
    Prepared(Value),
    Sign(Value),
    /// The package's own error.
    Error {
        code: String,
        message: String,
    },
    /// A host refusal: it wins over whatever the package returned.
    Refused {
        code: String,
        message: String,
    },
}

impl fmt::Display for Observed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Data(v) => write!(f, "data {v}"),
            Self::Prepared(v) => write!(f, "prepared {v}"),
            Self::Sign(v) => write!(f, "sign {v}"),
            Self::Error { code, message } => write!(f, "error [{code}] {message}"),
            Self::Refused { code, message } => write!(f, "refusal [{code}] {message}"),
        }
    }
}

impl Expect {
    /// `Ok` when the observed result is exactly the expected one.
    pub fn check(&self, observed: &Observed) -> Result<(), String> {
        let holds = match (self, observed) {
            (Self::Data(want), Observed::Data(got))
            | (Self::Prepared(want), Observed::Prepared(got))
            | (Self::Sign(want), Observed::Sign(got)) => want == got,
            (Self::Error(want), Observed::Error { code, .. })
            | (Self::Refused(want), Observed::Refused { code, .. }) => want == code,
            _ => false,
        };
        if holds {
            Ok(())
        } else {
            let want = serde_json::to_string(self).unwrap_or_default();
            Err(format!("expected {want}, got {observed}"))
        }
    }
}

impl Fixture {
    /// Parses a fixture, refusing a format newer than [`VERSION`].
    pub fn parse(text: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        Self::from_value(value)
    }

    /// As [`Fixture::parse`], from JSON already read (a test may vary it first).
    pub fn from_value(value: Value) -> Result<Self, String> {
        if let Some(version) = value.get("version").and_then(Value::as_u64)
            && version > u64::from(VERSION)
        {
            return Err(format!(
                "fixture format {version}; this aomi-sdk reads up to {VERSION}"
            ));
        }
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    /// Reads and parses a fixture file; errors name the file.
    pub fn read(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The case's recorded chain replies, ready to answer calls.
    pub fn replies(&self) -> Replies {
        Replies::new(
            self.evm_reads.clone(),
            self.svm_reads.clone(),
            self.simulations.clone(),
        )
    }

    /// The chains available to the guest from its recorded calls and active wallet.
    pub fn chains(&self, replies: &Replies) -> Vec<AgentChain> {
        let mut chains = replies.chains();
        if let Some(cluster) = &self.svm_cluster {
            let chain = AgentChain::Svm(cluster.clone());
            if !chains.contains(&chain) {
                chains.push(chain);
            }
        }
        chains
    }

    /// The case's HTTP exchanges, ready to answer requests.
    pub fn exchanges(&self) -> Exchanges {
        Exchanges::new(self.exchanges.clone(), self.secrets.clone())
    }
}

/// Judges a finished case, in this order: every chain reply and exchange was
/// used and nothing else was asked, the outcome is the expected one, the
/// summary the call set (`traced`) is the expected `trace`, and (unless the
/// host refused the call) the HTTP record count equals the exchange count.
pub fn verdict(
    expect: &Expect,
    observed: &Observed,
    trace: Option<&Summary>,
    traced: Option<&Summary>,
    replies: &Replies,
    exchanges: &Exchanges,
    http_records: usize,
) -> Result<(), String> {
    replies.finish()?;
    exchanges.finish()?;
    expect.check(observed)?;
    if trace != traced {
        let json = |s: Option<&Summary>| serde_json::to_string(&s).unwrap_or_default();
        return Err(format!(
            "expected trace {}, got {}",
            json(trace),
            json(traced)
        ));
    }
    if !matches!(observed, Observed::Refused { .. }) && http_records != exchanges.len() {
        return Err(format!(
            "{http_records} HTTP records for {} exchanges",
            exchanges.len()
        ));
    }
    Ok(())
}

/// Whether what the case returned is what the tool declares: `schema` is the
/// one `describe()` reports for it, and the output schema in it must be valid
/// ([`output_schema_error`]) and hold for the `data` value or the summary of a
/// `prepared` or `sign` outcome. An error or a refusal returns nothing to
/// check, and a component built before output schemas declares none.
pub fn check_output(schema: &str, observed: &Observed) -> Result<(), String> {
    let schema = serde_json::from_str(schema).map_err(|e| e.to_string())?;
    let (_, Some(output)) = split_tool_schema(schema) else {
        return Ok(());
    };
    if let Some(reason) = output_schema_error(&output) {
        return Err(reason);
    }
    let validator =
        jsonschema::validator_for(&output).map_err(|e| format!("the output schema: {e}"))?;
    let value = match observed {
        Observed::Data(value) => value,
        Observed::Prepared(value) | Observed::Sign(value) => &value["summary"],
        Observed::Error { .. } | Observed::Refused { .. } => return Ok(()),
    };
    let mismatches: Vec<String> = (validator.iter_errors(value))
        .map(|e| match e.instance_path.to_string() {
            path if path.is_empty() => e.to_string(),
            path => format!("{path}: {e}"),
        })
        .collect();
    if mismatches.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the output is not what output_schema() declares: {}",
            mismatches.join("; ")
        ))
    }
}

/// The fixture format's JSON Schema (draft 2020-12).
pub fn schema() -> Value {
    schemars::schema_for!(Fixture).to_value()
}

/// `0x`-prefixed lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold("0x".to_owned(), |mut out, b| {
        out.push_str(&format!("{b:02x}"));
        out
    })
}

/// Whole-byte hex, with or without `0x`.
pub fn unhex(text: &str) -> Result<Vec<u8>, String> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    if !digits.len().is_multiple_of(2) || !digits.is_ascii() {
        return Err(format!("`{text}` is not whole-byte hex"));
    }
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).map_err(|e| format!("`{text}`: {e}")))
        .collect()
}

#[cfg(test)]
mod tests;
