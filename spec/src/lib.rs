//! The rules Aomi judges a package by, public so a builder runs the same
//! checks the server does:
//!
//! - [`guards`]: the guard rule language (envelope, `guards.json`, `[contracts]`
//!   rows) and its checks; evaluating a transaction is the host's.
//! - [`tool_schema`]: the tool parameter schema grammar model providers accept.
//! - [`vocabulary`]: the chain and tag words an `aomi.yaml` may use.
//! - With the default `release` feature, the package and project root `aomi.yaml`
//!   validators, the deterministic release bundle and the release check
//!   (CONTRACT.md §8–§9, GUARDS.md A2). The Manager checks an upload with
//!   [`Bundle::open`] and [`Bundle::check`]; the runtime opens a live release
//!   the same way; `aomi build` packs and checks a folder with them.
//!
//! The checks that need Aomi's built-in guard rows take a
//! [`guards::Catalogue`]: the server passes its own, a local build passes
//! [`guards::EvaluatorIds`] (ids only, row checks left to publish).

pub mod guards;
pub mod tool_schema;
pub mod vocabulary;

#[cfg(feature = "release")]
mod agent;
#[cfg(feature = "release")]
pub mod aomi_yaml;
#[cfg(feature = "release")]
mod bundle;
#[cfg(feature = "release")]
mod contracts;
#[cfg(feature = "release")]
mod icon;
#[cfg(feature = "release")]
mod manifest;
#[cfg(feature = "release")]
pub mod migrate;
#[cfg(feature = "release")]
mod provenance;
#[cfg(feature = "release")]
pub mod version;
/// The YAML reader and writer of `aomi.yaml`.
pub use aomi_sandbox::yaml;

#[cfg(feature = "release")]
use std::fmt;

/// The `aomi:package` versions this host links, the newest of each major.
pub use aomi_sandbox::SERVED;
/// The `aomi:package` major this host runs: `contract` in `describe()`.
pub use aomi_sandbox::WORLD;
/// A `describe()` schema as its argument and output schemas, the key the output
/// schema travels under, and the rule that it states a structure.
pub use aomi_sandbox::{OUTPUT_SCHEMA_KEY, output_schema_error, split_tool_schema};
pub use guards::{Catalogue, EvaluatorIds};
pub use semver;
pub use vocabulary::{CHAINS, TAGS};

#[cfg(feature = "release")]
pub use agent::{
    AgentConfig, Audience, Listable, ListedRelease, Listing, ModelCost, Project, READ_ONLY_OMITS,
    RootManifest, RootPackage, Shortcut, Telegram, TelegramGroup, WalletMode, WalletRules,
};
#[cfg(feature = "release")]
pub use bundle::{
    BUNDLE_CAP, Bundle, COMPILE_LIMIT, CheckedRelease, Metadata, Release, SOURCE_TX_ARG, Tool,
    ToolAudience,
};
#[cfg(feature = "release")]
pub use contracts::{
    AccountRule, AddressRule, Approvals, Check, Claim, Contract, Decimals, Deployment, Descriptor,
    Expect, NATIVE, OwnToken, Position, TOKEN_REGISTRY, TOKEN_TAGS, TokenEntry, TokenOwner,
    TokenRegistry, Tokens, Write, is_address,
};
#[cfg(feature = "release")]
pub use manifest::{
    Kind, PackageHead, PackageManifest, Skill, StoredManifest, StoredSkill, StoredSlot, kind_of,
};
#[cfg(feature = "release")]
pub use provenance::{BUNDLE_FORMAT, BuiltBy, PROVENANCE, Provenance};

/// Why a release or agent config was refused. Codes are stable strings.
#[cfg(feature = "release")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RejectionCode {
    BundleInvalid,
    ManifestInvalid,
    NotAComponent,
    ContractMismatch,
    ToolsInvalid,
    TooLarge,
    CompileTooSlow,
    VersionInvalid,
    EngineInvalid,
    EngineMismatch,
    EngineUnsupported,
    ProvenanceInvalid,
    RangeInvalid,
    RangeUnsatisfied,
}

#[cfg(feature = "release")]
impl RejectionCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BundleInvalid => "bundle_invalid",
            Self::ManifestInvalid => "manifest_invalid",
            Self::NotAComponent => "not_a_component",
            Self::ContractMismatch => "contract_mismatch",
            Self::ToolsInvalid => "tools_invalid",
            Self::TooLarge => "too_large",
            Self::CompileTooSlow => "compile_too_slow",
            Self::VersionInvalid => "version_invalid",
            Self::EngineInvalid => "engine_invalid",
            Self::EngineMismatch => "engine_mismatch",
            Self::EngineUnsupported => "engine_unsupported",
            Self::ProvenanceInvalid => "provenance_invalid",
            Self::RangeInvalid => "range_invalid",
            Self::RangeUnsatisfied => "range_unsatisfied",
        }
    }
}

#[cfg(feature = "release")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseRejection {
    pub code: RejectionCode,
    pub message: String,
}

#[cfg(feature = "release")]
impl ReleaseRejection {
    pub fn new(code: RejectionCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[cfg(feature = "release")]
impl fmt::Display for ReleaseRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code.as_str(), self.message)
    }
}

#[cfg(feature = "release")]
impl std::error::Error for ReleaseRejection {}

/// Select the sole reader of a claim's part, or its uniquely named export
/// when that part has several readers. Imported aliases count as exports.
pub fn reader_index<'a>(
    label: &str,
    part: Option<&str>,
    readers: impl Iterator<Item = (&'a str, Option<&'a str>)> + Clone,
) -> Option<usize> {
    let candidates = readers.enumerate().filter(|(_, (_, scope))| *scope == part);
    let mut probe = candidates.clone();
    let (first, _) = probe.next()?;
    if probe.next().is_none() {
        return Some(first);
    }
    let alias = label.replace('-', "_");
    let mut named = candidates.filter(|(_, (name, _))| *name == alias);
    let (index, _) = named.next()?;
    named.next().is_none().then_some(index)
}

/// `[a-z0-9-]`, non-empty: package, agent and publisher names.
#[cfg(feature = "release")]
pub fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A relative path inside a package or root folder: `[A-Za-z0-9._-]` segments
/// joined by `/`, none empty, `.` or `..`, at most 100 bytes (one plain tar
/// header name, so the bundle needs no extension records).
#[cfg(feature = "release")]
fn check_path(path: &str) -> Result<(), String> {
    let safe = !path.is_empty()
        && path.len() <= 100
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
    if safe {
        Ok(())
    } else {
        Err(format!(
            "path {path:?} is not a plain relative path ([A-Za-z0-9._-] segments, at most 100 bytes)"
        ))
    }
}
