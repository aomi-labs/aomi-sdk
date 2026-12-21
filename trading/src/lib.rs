//! An auditable continuation format for delegated trades. The signing host
//! reconstructs the message and review from the same closed set of actions.
//! No network, private keys or signing code live here.
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod account;
pub use account::{Venue, position_id};

pub mod hyperliquid;
pub mod lighter;
pub mod quote;

pub type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    Mainnet,
    Testnet,
}

impl Network {
    pub fn name(self) -> &'static str {
        match self {
            Self::Mainnet => "mainnet",
            Self::Testnet => "testnet",
        }
    }

    pub fn lighter_chain(self) -> u64 {
        match self {
            Self::Mainnet => 304,
            Self::Testnet => 300,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub network: Network,
    pub owner: String,
    /// Host-issued generation. Absent for owner-only funding operations.
    pub binding: Option<String>,
    pub action: Action,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "venue",
    content = "request",
    rename_all = "lowercase",
    deny_unknown_fields
)]
pub enum Action {
    Hyperliquid(hyperliquid::Request),
    Lighter(lighter::Request),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Typed(Value),
    Personal(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Owner,
    Trading,
}

pub struct Review {
    pub role: Role,
    pub description: String,
    pub message: Message,
    pub expires_at_ms: u64,
}

/// Reviews use UTC across both hosts. Signed wire fields keep venue units.
pub fn utc(seconds: u64) -> Result<String> {
    let seconds = i64::try_from(seconds).map_err(|_| "invalid expiry")?;
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|date| date.format("%d %b %Y %H:%M:%S UTC").to_string())
        .ok_or("invalid expiry")
}

pub fn address(value: &str) -> bool {
    value.len() == 42
        && value.starts_with("0x")
        && value[2..].bytes().all(|c| c.is_ascii_hexdigit())
        && value[2..].bytes().any(|c| c != b'0')
}

impl Intent {
    pub fn parse(state: &Value) -> Result<Self> {
        let request: Self =
            serde_json::from_value(state.clone()).map_err(|_| "invalid trading action")?;
        if serde_json::to_value(&request).as_ref().ok() != Some(state) {
            return Err("non-canonical trading action");
        }
        Ok(request)
    }

    pub fn package(&self) -> &'static str {
        match self.action {
            Action::Hyperliquid(_) => "aomi/hyperliquid",
            Action::Lighter(_) => "aomi/lighter",
        }
    }

    pub fn review(&self, now: u64) -> Result<Review> {
        if !address(&self.owner) {
            return Err("invalid owner");
        }
        let mut review = match &self.action {
            Action::Hyperliquid(action) => action.review(self, now)?,
            Action::Lighter(action) => action.review(self.network, now)?,
        };
        if !matches!(&self.action, Action::Hyperliquid(request) if request.funding())
            && self.binding.as_deref().is_none_or(str::is_empty)
        {
            return Err("missing trading key generation");
        }
        if review.expires_at_ms <= now || review.expires_at_ms > now.saturating_add(5 * 60_000) {
            return Err("expired or excessively long trading request");
        }
        review.description = format!(
            "{} · {} {} · {}",
            review.description,
            &self.package()[5..],
            self.network.name(),
            self.owner
        );
        Ok(review)
    }
}
