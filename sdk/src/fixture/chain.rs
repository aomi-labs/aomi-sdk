//! Recorded chain replies. Every one answers one call that matches it exactly
//! (chain or cluster, method, params and, for EVM, the view) and is consumed
//! by it. A call no unused reply matches fails the case, as does a reply left
//! unused; both are found by key rather than by position.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The state an EVM read asks for: `"latest"`, `{"block": n}` or
/// `{"staged": [ids]}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum View {
    Latest,
    Block(u64),
    Staged(Vec<u32>),
}

/// A recorded `evm-read`: the case's agent chains include `chain_id`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvmRead {
    pub chain_id: u64,
    pub view: View,
    pub method: String,
    /// The exact JSON-RPC params the guest sends.
    pub params: Value,
    /// The JSON-RPC `result`; exactly one of `result` and `error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// A failed read, reported to the package as `chain_read_failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The block it says it was served at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

/// A recorded `svm-read`: the case's agent chains include `cluster`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SvmRead {
    pub cluster: String,
    pub method: String,
    pub params: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The slot it says it was served at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SimCall {
    pub to: String,
    /// 0x hex calldata.
    pub data: String,
    /// Wei as a decimal string; empty means zero.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SimRead {
    Call(SimCall),
    Balance(String),
}

/// The `simulation.run` request a recorded result answers. Addresses and hex
/// compare case-insensitively.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SimRequest {
    pub chain_id: u64,
    pub from: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prefix: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<SimCall>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<SimRead>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SimStatus {
    Succeeded,
    Reverted,
    Halted,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SimLog {
    pub address: String,
    /// 0x hex topics.
    #[serde(default)]
    pub topics: Vec<String>,
    /// 0x hex data.
    #[serde(default)]
    pub data: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SimOutcome {
    pub status: SimStatus,
    /// 0x hex.
    #[serde(default)]
    pub return_data: String,
    #[serde(default)]
    pub gas_used: u64,
    #[serde(default)]
    pub logs: Vec<SimLog>,
}

/// One result of a simulation's `reads`: hex return data or an error text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SimReadResult {
    Ok(String),
    Err(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SimResult {
    pub block: u64,
    pub block_hash: String,
    #[serde(default)]
    pub calls: Vec<SimOutcome>,
    #[serde(default)]
    pub reads: Vec<SimReadResult>,
}

/// A recorded `simulation.run`: the request it answers and its result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Simulation {
    pub request: SimRequest,
    pub result: SimResult,
}

/// A recorded read's answer: the JSON `result` as text and the block or slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadReply {
    pub result: String,
    pub at: Option<u64>,
}

/// A chain the agent has for the case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentChain {
    Evm(u64),
    Svm(String),
}

impl SimCall {
    fn lower(&self) -> Self {
        Self {
            to: self.to.to_lowercase(),
            data: self.data.to_lowercase(),
            value: self.value.clone(),
        }
    }
}

impl SimRequest {
    /// Addresses and hex lowercased, as requests are compared.
    pub fn normalized(&self) -> Self {
        Self {
            chain_id: self.chain_id,
            from: self.from.to_lowercase(),
            prefix: self.prefix.clone(),
            calls: self.calls.iter().map(SimCall::lower).collect(),
            reads: self
                .reads
                .iter()
                .map(|read| match read {
                    SimRead::Call(call) => SimRead::Call(call.lower()),
                    SimRead::Balance(address) => SimRead::Balance(address.to_lowercase()),
                })
                .collect(),
        }
    }
}

fn answer(
    result: &Option<Value>,
    error: &Option<String>,
    at: Option<u64>,
) -> Result<ReadReply, String> {
    match (result, error) {
        (Some(result), None) => Ok(ReadReply {
            result: result.to_string(),
            at,
        }),
        (None, Some(error)) => Err(error.clone()),
        _ => Err("fixture chain reply needs exactly one of `result` and `error`".into()),
    }
}

/// The recorded chain replies of one case, each consumed by the call it matches.
#[derive(Clone, Debug)]
pub struct Replies {
    evm: Vec<(EvmRead, bool)>,
    svm: Vec<(SvmRead, bool)>,
    sims: Vec<(Simulation, bool)>,
    unexpected: Vec<String>,
}

impl Replies {
    pub fn new(evm: Vec<EvmRead>, svm: Vec<SvmRead>, sims: Vec<Simulation>) -> Self {
        Self {
            evm: evm.into_iter().map(|r| (r, false)).collect(),
            svm: svm.into_iter().map(|r| (r, false)).collect(),
            sims: sims
                .into_iter()
                .map(|mut s| {
                    s.request = s.request.normalized();
                    (s, false)
                })
                .collect(),
            unexpected: Vec::new(),
        }
    }

    /// The agent's chains for the case: every chain a recorded reply names,
    /// EVM reads first, then simulations, then SVM reads.
    pub fn chains(&self) -> Vec<AgentChain> {
        let mut chains = Vec::new();
        let named = self
            .evm
            .iter()
            .map(|(r, _)| AgentChain::Evm(r.chain_id))
            .chain(
                self.sims
                    .iter()
                    .map(|(s, _)| AgentChain::Evm(s.request.chain_id)),
            )
            .chain(
                self.svm
                    .iter()
                    .map(|(r, _)| AgentChain::Svm(r.cluster.clone())),
            );
        for chain in named {
            if !chains.contains(&chain) {
                chains.push(chain);
            }
        }
        chains
    }

    /// Answers an EVM read; `Err` (the host reports `chain_read_failed`) for a
    /// recorded failure or a read no unused reply matches.
    pub fn evm_read(
        &mut self,
        chain_id: u64,
        view: &View,
        method: &str,
        params: &Value,
    ) -> Result<ReadReply, String> {
        let found = self.evm.iter_mut().find(|(r, used)| {
            !used
                && r.chain_id == chain_id
                && r.view == *view
                && r.method == method
                && r.params == *params
        });
        if let Some((read, used)) = found {
            *used = true;
            return answer(&read.result, &read.error, read.at);
        }
        let near: Vec<String> = self
            .evm
            .iter()
            .filter(|(r, used)| !used && r.chain_id == chain_id && r.method == method)
            .map(|(r, _)| format!("view {:?} params {}", r.view, r.params))
            .collect();
        Err(self.refuse(format!(
            "unexpected evm read: chain {chain_id} {method} view {view:?} params {params}{}",
            near_text(&near)
        )))
    }

    pub fn svm_read(
        &mut self,
        cluster: &str,
        method: &str,
        params: &Value,
    ) -> Result<ReadReply, String> {
        let found = self.svm.iter_mut().find(|(r, used)| {
            !used && r.cluster == cluster && r.method == method && r.params == *params
        });
        if let Some((read, used)) = found {
            *used = true;
            return answer(&read.result, &read.error, read.at);
        }
        let near: Vec<String> = self
            .svm
            .iter()
            .filter(|(r, used)| !used && r.cluster == cluster && r.method == method)
            .map(|(r, _)| format!("params {}", r.params))
            .collect();
        Err(self.refuse(format!(
            "unexpected svm read: {cluster} {method} params {params}{}",
            near_text(&near)
        )))
    }

    /// Answers a simulation whose whole request matches a recorded one.
    pub fn simulate(&mut self, request: &SimRequest) -> Result<SimResult, String> {
        let spec = request.normalized();
        let found = self
            .sims
            .iter_mut()
            .find(|(s, used)| !used && s.request == spec);
        if let Some((sim, used)) = found {
            *used = true;
            return Ok(sim.result.clone());
        }
        let near: Vec<String> = self
            .sims
            .iter()
            .filter(|(s, used)| !used && s.request.chain_id == spec.chain_id)
            .map(|(s, _)| serde_json::to_string(&s.request).unwrap_or_default())
            .collect();
        let asked = serde_json::to_string(&spec).unwrap_or_default();
        Err(self.refuse(format!(
            "unexpected simulation: {asked}{}",
            near_text(&near)
        )))
    }

    fn refuse(&mut self, message: String) -> String {
        self.unexpected.push(message.clone());
        message
    }

    /// Fails when a call was unexpected or a reply was never consumed.
    pub fn finish(&self) -> Result<(), String> {
        let mut problems = self.unexpected.clone();
        let unused =
            self.evm
                .iter()
                .filter(|(_, used)| !used)
                .map(|(r, _)| {
                    format!(
                        "evm read chain {} {} view {:?} params {}",
                        r.chain_id, r.method, r.view, r.params
                    )
                })
                .chain(self.svm.iter().filter(|(_, used)| !used).map(|(r, _)| {
                    format!("svm read {} {} params {}", r.cluster, r.method, r.params)
                }))
                .chain(
                    self.sims
                        .iter()
                        .filter(|(_, used)| !used)
                        .map(|(s, _)| format!("simulation on chain {}", s.request.chain_id)),
                );
        problems.extend(unused.map(|u| format!("expected chain call not made: {u}")));
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("; "))
        }
    }
}

fn near_text(declared: &[String]) -> String {
    if declared.is_empty() {
        "; no unused expectation for this chain and method".into()
    } else {
        format!("; unused expectations here: {}", declared.join(" | "))
    }
}
