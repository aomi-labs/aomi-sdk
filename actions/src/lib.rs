//! The private service entry point of a reviewed component. Inputs contain
//! public facts only. Secrets are bound to outgoing requests by the host.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub package: String,
    pub network: String,
    pub owner: String,
    pub now_ms: u64,
    pub key: Option<Key>,
    pub operation: Operation,
}

/// Never exposed as agent tools. A fresh instance is used for each operation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    /// Classify the exact argument combination before allowing any effect.
    Access {
        tool: String,
        args: Value,
    },
    Reserve {
        account: Option<String>,
        options: Value,
    },
    Identify {
        compressed: String,
        point: String,
    },
    Refresh {
        resume: bool,
    },
    Read {
        args: Value,
    },
    Portfolio,
    /// Bind observed HTTP records and the caller's arguments to the proposal.
    Verify {
        tool: String,
        args: Value,
        proposal: Value,
        records: Vec<Observation>,
    },
    Transaction {
        tool: String,
        args: Value,
        leg: Value,
    },
    /// Pure reconstruction is separate from checking current remote authority.
    Review {
        state: Value,
        live: bool,
    },
    Dispatch {
        state: Value,
        id: String,
    },
    Reconcile {
        state: Value,
        id: String,
        previous: Value,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Observation {
    pub host: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub body: Option<String>,
}

/// Classification does not confer authority. The host checks principal,
/// permission, generation, phase and the confirmed action independently.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "access", rename_all = "snake_case", deny_unknown_fields)]
pub enum Access {
    Read,
    Private { account: Option<String> },
    Reserve { resume: bool },
    Disable,
    Prepare,
    Continue { receipt_only: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Restricted,
    Active,
    Disabled,
    Revoked,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Key {
    pub id: String,
    pub address: String,
    pub account: Option<String>,
    pub status: Status,
    pub expires_at_ms: u64,
    pub public_key: String,
    pub identifier: String,
    pub sequence: u64,
    pub attributes: Value,
    pub registering_until_ms: u64,
    pub paused: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reservation {
    pub attributes: Value,
    pub expires_at_ms: u64,
    pub needs_point: bool,
    pub recovery_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Identity {
    pub public_key: String,
    pub identifier: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Update {
    pub status: Status,
    pub attributes: Value,
    /// Optional new access-management link for this account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_url: Option<String>,
}

/// The immutable part of the approval. The service alone interprets state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub owner: String,
    pub network: String,
    pub binding: Option<String>,
    pub state: Value,
    pub exclusive: bool,
    pub replay: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Authority {
    Owner,
    Delegate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Grant,
    Revoke,
    Use,
    Reduce,
    Funds,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Payload {
    Personal(String),
    Typed(Value),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub signer: Authority,
    pub change: Change,
    pub payload: Payload,
    pub expires_at_ms: u64,
    /// Remote registration may outlive local consent.
    pub registering_until_ms: Option<u64>,
    pub proof: Option<String>,
    pub display: Display,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Display {
    pub title: String,
    pub action: String,
    pub terms: String,
    pub warning: Option<String>,
    pub effects: Vec<Effect>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    pub kind: String,
    pub asset: String,
    pub symbol: String,
    pub amount: String,
    pub label: String,
    pub estimated: bool,
}

/// Why a service refused an operation, sent as the code of its error reply.
/// Only a complete answer that breaks a rule is `Rejected`. A timeout, a
/// custody failure, an unreadable reply and any other code are `Unavailable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Rejected,
    Unavailable,
}

impl Refusal {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Rejected => "service_rejected",
            Self::Unavailable => "service_unavailable",
        }
    }
    pub fn of(code: &str) -> Self {
        if code == Self::Rejected.code() {
            Self::Rejected
        } else {
            Self::Unavailable
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for Refusal {}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub update: Option<Update>,
    pub result: Value,
    pub outcome: Outcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Applied,
    Rejected,
    Pending,
    Unknown,
}

/// A short-lived personal signature over delimited numeric fields. The
/// component orders the fields. Only the host supplies account and expiry,
/// appends the compact signature and sends the Authorization header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedHeader {
    pub separator: char,
    pub fields: Vec<HeaderField>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeaderField {
    Account,
    Expires,
    Index(u64),
}

/// Approved requests use opaque placeholders. No response may contain the
/// injected values. A read credential is tied to a short-lived header.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Get {
        url: String,
        auth: Option<SignedHeader>,
    },
    Query {
        url: String,
        body: Value,
    },
    Send {
        url: String,
        body: Value,
        format: Format,
        grant: Option<Grant>,
    },
    Wait {
        millis: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Json,
    Form,
}

/// Reference a prior owner approval by both id and exact signed message.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub commit: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::Refusal;

    #[test]
    fn only_the_rejected_code_is_a_rejection() {
        for refusal in [Refusal::Rejected, Refusal::Unavailable] {
            assert_eq!(Refusal::of(refusal.code()), refusal);
        }
        for code in ["service_refused", "package_timeout", "", "Service_Rejected"] {
            assert_eq!(Refusal::of(code), Refusal::Unavailable);
        }
    }
}
