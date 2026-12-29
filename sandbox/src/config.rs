//! The part of `aomi.toml` (CONTRACT.md §8) the host enforces: the sandbox's
//! keys and `[tools]`, which dispatch reads. Other keys (description, icon,
//! skills, guards) are ignored when parsing.

use std::collections::BTreeMap;
use std::str::FromStr;
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::grant::HttpGrant;
use crate::{Error, ErrorCode};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SecretOwner {
    Builder,
    Person,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SecretEncoding {
    #[default]
    Utf8,
    Base64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Evm,
    Svm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SignatureKind {
    EvmTypedData,
    EvmMessage,
    SvmMessage,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct PackageConfig {
    pub package: PackageInfo,
    #[serde(default)]
    pub wallet: Option<WalletPolicy>,
    #[serde(default)]
    pub secrets: Vec<SecretSlot>,
    #[serde(default)]
    pub network: Network,
    #[serde(default)]
    pub capabilities: Capabilities,
    /// The HTTP requests each reader may send, by reader name. Empty: readers
    /// reach every listed host, and the host does not run them for an agent's
    /// own code when the package has hosts.
    #[serde(default)]
    pub readers: BTreeMap<String, Vec<HttpGrant>>,
    #[serde(default)]
    pub limits: LimitsConfig,
    /// `[tools.<name>]`, by the tool's short name.
    #[serde(default)]
    pub tools: BTreeMap<String, ToolConfig>,
}

/// A wallet the package's service manages for each person, made only when they
/// connect. It always starts in Ask.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WalletPolicy {
    /// Always `true`.
    pub agent: bool,
    /// Always `ask`: a new wallet asks before it signs.
    pub default: InitialWalletMode,
    /// Whether the wallet can never sign instantly. When `false`, the person
    /// may allow it.
    pub ask_only: bool,
    /// Whether the package can find the accounts a person already has at the
    /// service.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub portfolio: bool,
    /// Which of the `permissions.http` hosts the service handler may call. None
    /// when left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// The tools that may make the wallet, by short name. At least one.
    pub make_on: Vec<String>,
    /// What the wallet is for, shown to the person. At most 256 bytes.
    pub note: String,
    /// The tool whose transactions fund the account from the person's own
    /// wallet. Verified releases only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deposit: Option<OwnerDeposit>,
}

/// How a person funds a managed wallet's account.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OwnerDeposit {
    /// The deposit tool's short name.
    pub tool: String,
    /// The EVM chain id the deposit is sent on.
    pub chain: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum InitialWalletMode {
    Ask,
}

impl WalletPolicy {
    pub fn validate(&self) -> Result<(), Error> {
        if !self.agent
            || self.make_on.is_empty()
            || self.make_on.iter().any(|name| {
                name.is_empty()
                    || name.len() > 64
                    || !name
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            })
            || self.note.trim().is_empty()
            || self.note.len() > 256
        {
            return Err(Error::new(
                ErrorCode::ContractMismatch,
                "wallet requires agent, explicit setup tools and a short note",
            ));
        }
        Ok(())
    }
}

/// What `describe()` does not say about a tool.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolConfig {
    /// Places orders or changes state off-chain. Read-only agents refuse it
    /// and cannot list its package; with network hosts, they need an
    /// explicit `writes = false` (unset is unclassified).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "bool")]
    pub writes: Option<bool>,
    /// Path of a monochrome SVG for the tool's rows; the package icon when
    /// unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub icon: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct PackageInfo {
    /// `[a-z0-9-]`, the tool prefix.
    pub name: String,
}

/// A key the package's requests need, used in exactly one way: `header`,
/// `query`, `hmac` or `reveal`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SecretSlot {
    /// The slot's name, used when setting its value.
    pub name: String,
    /// Help text shown in Build and the Library where the value is entered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub description: Option<String>,
    /// Whose key it is: `builder` for yours, `person` for each user's own.
    pub owner: SecretOwner,
    /// Whether a tool call fails when no value is set.
    #[serde(default)]
    pub required: bool,
    /// The hosts that receive the value, each also in `permissions.http`.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// The request header that carries the value.
    pub header: Option<String>,
    /// With `header`: the text around the value, such as `Bearer {}`.
    pub format: Option<String>,
    /// The query parameter that carries the value.
    pub query: Option<String>,
    /// Whether the code may sign with the value, without seeing it.
    #[serde(default)]
    pub hmac: bool,
    /// With `hmac`: how the key is written, `utf8` or `base64`.
    #[serde(default)]
    pub encoding: SecretEncoding,
    /// Whether the code may read the value itself. `builder` keys only.
    #[serde(default)]
    pub reveal: bool,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
pub struct Network {
    /// Exact HTTPS host names; empty means no HTTP.
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub pace: Vec<Pace>,
}

/// One `[[network.pace]]` token bucket, shared by every call of the package.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct Pace {
    pub host: String,
    /// `"<n>/<duration>"`, for example `"4/1400ms"`.
    #[schemars(with = "String")]
    pub rate: Rate,
    /// Bucket size; defaults to the rate's count.
    pub burst: Option<u32>,
    /// Path-prefix cost; a path matching none costs 1.
    #[serde(default)]
    pub weights: BTreeMap<String, u32>,
    #[serde(default, deserialize_with = "duration")]
    #[schemars(with = "Option<String>")]
    pub max_wait: Option<Duration>,
    /// No pacing when this slot has a value.
    pub skip_with: Option<String>,
}

/// `"<n>/<duration>"`, for example `"4/1400ms"` or `"18/60s"`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rate {
    pub count: u32,
    pub per: Duration,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
pub struct Capabilities {
    #[serde(default)]
    pub transactions: Vec<Family>,
    #[serde(default)]
    pub signatures: Vec<SignatureCapability>,
}

/// One kind of message a package may ask a person to sign.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SignatureCapability {
    /// The kind of message: `evm-typed-data`, `evm-message` or `svm-message`.
    pub kind: SignatureKind,
    /// For typed data: the domains it may be for.
    #[serde(default)]
    pub domains: Vec<SignatureDomain>,
    /// For typed data: the message types allowed.
    #[serde(default)]
    pub primary_types: Vec<String>,
}

/// A typed-data domain. With `chain_id` it needs `verifying_contract`; without
/// one it matches only messages that name no chain.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct SignatureDomain {
    /// The domain's EVM chain id.
    pub chain_id: Option<u64>,
    /// The contract that checks the signature.
    pub verifying_contract: Option<String>,
    /// The domain's name.
    pub name: Option<String>,
    /// The domain's version.
    pub version: Option<String>,
}

impl SignatureDomain {
    /// An EIP-712 domain chain ID, as a JSON number or decimal or hex string.
    pub fn chain(value: &serde_json::Value) -> Option<u64> {
        match value {
            serde_json::Value::Number(number) => number.as_u64(),
            serde_json::Value::String(text) => match text.strip_prefix("0x") {
                Some(hex) => u64::from_str_radix(hex, 16).ok(),
                None => text.parse().ok(),
            },
            _ => None,
        }
    }
}

/// Limits for each tool call.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
pub struct LimitsConfig {
    /// Seconds a call may take: 30 when left out, at most 120.
    pub timeout_s: Option<u64>,
    /// Memory in MiB: 64 when left out, at most 256.
    pub memory_mib: Option<u64>,
    /// HTTP requests: 16 when left out, at most 64.
    pub http_requests: Option<u32>,
    /// Chain reads: 32 when left out, at most 128.
    pub chain_reads: Option<u32>,
}

/// `aomi.yaml` `permissions` as the sections [`PackageConfig`] reads:
/// `http` (a host name or `{ host, rate, … }`) to `network.hosts` and
/// `network.pace`, `secrets`, `limits`, `readers`, and `transactions` / `signatures`
/// to `capabilities`.
pub fn permission_sections(
    permissions: &serde_json::Value,
) -> serde_json::Map<String, serde_json::Value> {
    use serde_json::{Map, Value, json};
    let mut out = Map::new();
    let empty = Vec::new();
    let list = |key: &str| {
        permissions
            .get(key)
            .and_then(Value::as_array)
            .unwrap_or(&empty)
    };
    let http = list("http");
    if !http.is_empty() {
        let mut hosts: Vec<Value> = Vec::new();
        let mut pace = Vec::new();
        for entry in http {
            let host = match entry {
                Value::Object(paced) => {
                    pace.push(Value::Object(paced.clone()));
                    paced.get("host").cloned().unwrap_or(Value::Null)
                }
                other => other.clone(),
            };
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
        let mut network = json!({ "hosts": hosts });
        if !pace.is_empty() {
            network["pace"] = Value::Array(pace);
        }
        out.insert("network".into(), network);
    }
    if !list("secrets").is_empty() {
        out.insert("secrets".into(), Value::Array(list("secrets").clone()));
    }
    if let Some(limits) = permissions.get("limits").filter(|l| !l.is_null()) {
        out.insert("limits".into(), limits.clone());
    }
    if let Some(readers) = permissions.get("readers").filter(|r| !r.is_null()) {
        out.insert("readers".into(), readers.clone());
    }
    let mut capabilities = Map::new();
    for key in ["transactions", "signatures"] {
        if !list(key).is_empty() {
            capabilities.insert(key.into(), Value::Array(list(key).clone()));
        }
    }
    if !capabilities.is_empty() {
        out.insert("capabilities".into(), Value::Object(capabilities));
    }
    out
}

impl PackageConfig {
    /// Host permissions for both native fixtures and WASM calls.
    pub fn permission_fields(
        node: &crate::yaml::Node,
    ) -> serde_json::Map<String, serde_json::Value> {
        let permissions = node
            .get("permissions")
            .map(crate::yaml::Node::json)
            .unwrap_or_default();
        let mut root = permission_sections(&permissions);
        if let Some(wallet) = node.get("wallet") {
            root.insert("wallet".into(), wallet.json());
        }
        root
    }

    /// The package name and host permissions. The full file is checked by aomi-spec.
    pub fn from_aomi_yaml(text: &str) -> Result<Self, String> {
        let node = crate::yaml::load(text)?;
        let name = node
            .get("package")
            .and_then(|p| p.get("name"))
            .map(crate::yaml::Node::json);
        let mut root = Self::permission_fields(&node);
        root.insert("package".into(), serde_json::json!({ "name": name }));
        serde_json::from_value(serde_json::Value::Object(root)).map_err(|e| e.to_string())
    }

    /// A service never inherits the guest's secrets or general HTTP access.
    /// Only a portfolio read can make ordinary requests to service hosts.
    #[cfg(any(feature = "runtime", test))]
    pub(crate) fn for_service(&self, portfolio: bool) -> Result<Self, Error> {
        let policy = self
            .wallet
            .as_ref()
            .filter(|w| !portfolio || w.portfolio)
            .ok_or_else(|| Error::new(ErrorCode::SignNotDeclared, "undeclared service"))?;
        let mut service = self.clone();
        service.secrets.clear();
        service.readers.clear();
        if portfolio {
            service
                .network
                .hosts
                .retain(|host| policy.hosts.contains(host));
            service
                .network
                .pace
                .retain(|p| policy.hosts.contains(&p.host));
        } else {
            service.network = Network::default();
        }
        Ok(service)
    }

    /// Checks what the host relies on. Failures are `contract_mismatch`.
    pub fn validate(&self) -> Result<(), Error> {
        let fail = |message: String| Err(Error::new(ErrorCode::ContractMismatch, message));
        if let Some(policy) = &self.wallet {
            policy.validate()?;
            for host in &policy.hosts {
                if !self.network.hosts.contains(host) {
                    return fail(format!(
                        "wallet.hosts requires an exact permissions.http entry for {host:?}"
                    ));
                }
            }
        }
        let name = &self.package.name;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return fail(format!("package name {name:?} is not [a-z0-9-]"));
        }
        for host in &self.network.hosts {
            if host.is_empty()
                || !host
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
            {
                return fail(format!("network host {host:?} is not an exact host name"));
            }
        }
        for (reader, grants) in &self.readers {
            for grant in grants {
                if !self.allows(&grant.host) {
                    return fail(format!(
                        "reader {reader} lists host {} that is not in [network] hosts",
                        grant.host
                    ));
                }
                if let Some(problem) = grant.problem() {
                    return fail(format!("reader {reader}: {problem}"));
                }
            }
        }
        for slot in &self.secrets {
            let uses = [
                slot.header.is_some(),
                slot.query.is_some(),
                slot.hmac,
                slot.reveal,
            ];
            if uses.iter().filter(|used| **used).count() != 1 {
                return fail(format!(
                    "secret {} must have exactly one of header, query, hmac, reveal",
                    slot.name
                ));
            }
            if slot.reveal && slot.owner != SecretOwner::Builder {
                return fail(format!("secret {}: only builder slots reveal", slot.name));
            }
            if slot.format.is_some() && slot.header.is_none() {
                return fail(format!("secret {}: format needs header", slot.name));
            }
            if let Some(host) = slot.hosts.iter().find(|h| !self.allows(h)) {
                return fail(format!(
                    "secret {} lists host {host} that is not in [network] hosts",
                    slot.name
                ));
            }
            if self.secrets.iter().filter(|s| s.name == slot.name).count() > 1 {
                return fail(format!("secret {} is declared twice", slot.name));
            }
        }
        let domains = self.capabilities.signatures.iter().flat_map(|s| &s.domains);
        for domain in domains {
            if domain.chain_id.is_some() && domain.verifying_contract.is_none() {
                return fail(
                    "a signature domain with a chain_id needs its verifying_contract".into(),
                );
            }
            if domain.chain_id.is_none() && domain.name.is_none() {
                return fail("a chain-independent signature domain needs its name".into());
            }
        }
        for pace in &self.network.pace {
            if !self.allows(&pace.host) {
                return fail(format!("pace host {} is not in [network] hosts", pace.host));
            }
            if pace.max_wait.is_some_and(|wait| wait > MAX_WAIT_CAP) {
                return fail(format!("pace {}: max_wait is above 10s", pace.host));
            }
            if let Some(slot) = &pace.skip_with
                && self.slot(slot).is_none()
            {
                return fail(format!(
                    "pace {}: skip_with {slot} is not a slot",
                    pace.host
                ));
            }
        }
        Ok(())
    }

    pub fn allows(&self, host: &str) -> bool {
        self.network.hosts.iter().any(|h| h == host)
    }

    /// Whether each reader's HTTP is known: the package has no host, or it
    /// lists what its readers may send.
    pub fn scoped_readers(&self) -> bool {
        self.network.hosts.is_empty() || !self.readers.is_empty()
    }

    pub fn slot(&self, name: &str) -> Option<&SecretSlot> {
        self.secrets.iter().find(|s| s.name == name)
    }

    pub fn pace(&self, host: &str) -> Option<&Pace> {
        self.network.pace.iter().find(|p| p.host == host)
    }
}

const MAX_WAIT_CAP: Duration = Duration::from_secs(10);

impl Pace {
    pub fn burst(&self) -> f64 {
        f64::from(self.burst.unwrap_or(self.rate.count))
    }

    /// Tokens per second.
    pub fn per_second(&self) -> f64 {
        f64::from(self.rate.count) / self.rate.per.as_secs_f64()
    }

    pub fn max_wait(&self) -> Duration {
        self.max_wait
            .unwrap_or(Duration::from_secs(4))
            .min(MAX_WAIT_CAP)
    }

    /// The weight of the longest matching path prefix, else 1.
    pub fn cost(&self, path: &str) -> f64 {
        let path = path.split('?').next().unwrap_or(path);
        let weight = self
            .weights
            .iter()
            .filter(|(prefix, _)| path.starts_with(prefix.as_str()))
            .max_by_key(|(prefix, _)| prefix.len())
            .map_or(1, |(_, weight)| *weight);
        f64::from(weight)
    }
}

impl FromStr for Rate {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let (count, per) = text
            .split_once('/')
            .ok_or_else(|| format!("rate {text:?} is not <n>/<duration>"))?;
        let count: u32 = count
            .trim()
            .parse()
            .map_err(|_| format!("rate {text:?} has a bad count"))?;
        let per = parse_duration(per.trim())?;
        if count == 0 || per.is_zero() {
            return Err(format!("rate {text:?} must be positive"));
        }
        Ok(Self { count, per })
    }
}

impl<'de> Deserialize<'de> for Rate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

fn duration<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Duration>, D::Error> {
    Option::<String>::deserialize(deserializer)?
        .map(|text| parse_duration(&text).map_err(serde::de::Error::custom))
        .transpose()
}

/// `"1400ms"`, `"4s"` or `"2m"`.
fn parse_duration(text: &str) -> Result<Duration, String> {
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .ok_or_else(|| format!("duration {text:?} has no unit"))?;
    let (value, unit) = text.split_at(split);
    let value: u64 = value
        .parse()
        .map_err(|_| format!("duration {text:?} has a bad value"))?;
    match unit {
        "ms" => Ok(Duration::from_millis(value)),
        "s" => Ok(Duration::from_secs(value)),
        "m" => value
            .checked_mul(60)
            .map(Duration::from_secs)
            .ok_or_else(|| format!("duration {text:?} is too long")),
        _ => Err(format!("duration {text:?} has an unknown unit")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CIRCLE: &str = r#"
[package]
name = "circle"
description = "Move USDC across chains with Circle Gateway."
icon = "icon.svg"
version = "1.0.0"
engine = "^1.0"
skills = [{ id = "gateway", path = "skills/gateway.md", description = "Gateway balances and transfers" }]
guards = "guards.json"

[[secrets]]
name = "CIRCLE_API_KEY"
owner = "builder"
description = "Circle Gateway API key"
required = false
hosts = ["gateway-api.circle.com"]
header = "authorization"
format = "Bearer {}"

[network]
hosts = ["gateway-api.circle.com"]

[[network.pace]]
host = "gateway-api.circle.com"
rate = "4/1400ms"
weights = { "/v1/transfer" = 3 }
max_wait = "2s"

[capabilities]
transactions = ["evm"]

[[capabilities.signatures]]
kind = "evm-typed-data"
domains = [{ chain_id = 8453, verifying_contract = "0x0000000000000000000000000000000000000001" }]
primary_types = ["BurnIntent"]

[limits]
timeout_s = 45
"#;

    #[test]
    fn parses_the_contract_example() {
        let config: PackageConfig = toml::from_str(CIRCLE).unwrap();
        config.validate().unwrap();
        let pace = config.pace("gateway-api.circle.com").unwrap();
        assert_eq!(pace.rate.per, Duration::from_millis(1400));
        assert_eq!(pace.cost("/v1/transfer?x=1"), 3.0);
        assert_eq!(pace.cost("/v1/estimate"), 1.0);
        assert_eq!(pace.max_wait(), Duration::from_secs(2));
        assert_eq!(config.limits.timeout_s, Some(45));
        assert_eq!(config.capabilities.transactions, vec![Family::Evm]);
    }

    #[test]
    fn service_egress_is_an_explicit_subset_and_preserves_rate_limits() {
        let mut config: PackageConfig = toml::from_str(CIRCLE).unwrap();
        assert!(config.for_service(true).is_err());
        let approved = "gateway-api.circle.com";
        config.wallet = Some(WalletPolicy {
            agent: true,
            default: InitialWalletMode::Ask,
            ask_only: false,
            portfolio: true,
            hosts: vec![],
            make_on: vec!["connect".into()],
            note: "Authorize a service account".into(),
            deposit: None,
        });
        config.network.hosts.push("quotes.example".into());
        let empty = config.for_service(true).unwrap();
        assert!(empty.network.hosts.is_empty() && empty.network.pace.is_empty());
        config.wallet.as_mut().unwrap().hosts.push(approved.into());
        let read = config.for_service(true).unwrap();
        assert_eq!(read.network.hosts, [approved]);
        assert!(read.pace(approved).is_some());
        assert!(read.secrets.is_empty());
        assert!(config.for_service(false).unwrap().network.hosts.is_empty());
        assert!(config.network.hosts.iter().any(|h| h == "quotes.example"));
        config.wallet.as_mut().unwrap().portfolio = false;
        assert!(config.for_service(true).is_err());
    }

    #[test]
    fn refuses_a_duration_that_overflows() {
        assert!(parse_duration("18446744073709551615m").is_err());
        assert_eq!(parse_duration("2m"), Ok(Duration::from_secs(120)));
    }

    #[test]
    fn refuses_a_slot_host_outside_network() {
        let text = CIRCLE.replace(
            "hosts = [\"gateway-api.circle.com\"]\nheader",
            "hosts = [\"evil.example\"]\nheader",
        );
        let config: PackageConfig = toml::from_str(&text).unwrap();
        let error = config.validate().unwrap_err();
        assert_eq!(error.code, ErrorCode::ContractMismatch);
        assert!(error.message.contains("evil.example"), "{error}");
    }

    #[test]
    fn managed_keys_always_start_in_ask_and_require_connect() {
        let source = "package:\n  name: exchange\nwallet:\n  agent: true\n  default: ask\n  ask_only: false\n  make_on: [connect]\n  note: Signs an approved order\n";
        let config = PackageConfig::from_aomi_yaml(source).unwrap();
        config.validate().unwrap();
        assert!(!config.wallet.as_ref().unwrap().ask_only);
        let mut config = config;
        assert!(config.wallet.as_ref().unwrap().hosts.is_empty());
        config
            .wallet
            .as_mut()
            .unwrap()
            .hosts
            .push("service.example".into());
        config.network.hosts = vec!["quotes.example".into()];
        assert!(config.validate().is_err());
        config.network.hosts.push("service.example".into());
        config.validate().unwrap();
        assert!(
            PackageConfig::from_aomi_yaml(&source.replace("default: ask", "default: instant"))
                .is_err()
        );
        for invalid in [
            source.replace("[connect]", "[]"),
            source.replace("agent: true", "agent: false"),
        ] {
            assert!(
                PackageConfig::from_aomi_yaml(&invalid)
                    .unwrap()
                    .validate()
                    .is_err()
            );
        }
    }
}
