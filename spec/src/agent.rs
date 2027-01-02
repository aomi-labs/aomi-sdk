//! The project root's `aomi.yaml`: `project`, `packages` and `agents` (the
//! same YAML rules as a package's `aomi.yaml`). Unknown keys are errors. [`RootManifest::agent`] resolves one agent to the
//! [`AgentConfig`] stored in `agent_configs.config`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use aomi_sandbox::Family;
use schemars::JsonSchema;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::version::{Candidate, default_range, resolve};
use crate::vocabulary::{TAGS, chain_scope, chains_schema, family, read_chains, wildcard_family};
use crate::{RejectionCode, ReleaseRejection, check_path, is_name};

/// A project root: who publishes, its package folders and its agents.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RootManifest {
    /// Who publishes this project.
    pub project: Project,
    /// The package folders, each a path relative to this file. None twice.
    #[serde(default)]
    pub packages: Vec<RootPackage>,
    /// The agents this project publishes. Each needs its own `name`.
    #[serde(default)]
    pub agents: Vec<AgentConfig>,
}

/// Who publishes a project.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// Your publisher name, lowercase `[a-z0-9-]`: the first half of every id,
    /// as in `alice/prices`.
    pub publisher: String,
}

/// One `packages` entry: a package folder, relative to the root.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(transparent)]
#[schemars(transparent)]
pub struct RootPackage {
    pub path: String,
}

/// One agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    /// The agent's id under your publisher, lowercase `[a-z0-9-]`.
    pub name: String,
    /// The name people see for the agent. Not empty.
    pub display_name: String,
    /// Path of a `.md` file that tells the agent how to act and speak. It
    /// guides the model; it enforces nothing.
    pub voice: Option<String>,
    /// Chain names or family wildcards (`evm:*`, `svm:*`) the agent works on.
    /// Left out, it is every chain of its packages. Not an empty list.
    #[serde(
        default,
        deserialize_with = "read_chains",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(schema_with = "chains_schema")]
    pub chains: Option<Vec<String>>,
    /// The packages the agent always has: `publisher/name`, with an optional
    /// `@range`, or `tag:<tag>` for every package with that tag.
    #[serde(default)]
    pub packages: Vec<String>,
    /// Packages that start on in the agent's chats and that a person can turn
    /// off, written as in `packages`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub defaults: Vec<String>,
    /// Stored only: the semver range of each registry package id in
    /// `packages` and `defaults`, filled by `select`. A written `versions`
    /// key is refused. A config stored without it follows each package's
    /// live release.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(skip)]
    pub versions: BTreeMap<String, String>,
    /// Packages to leave out of what `packages`, `defaults` and `extends` bring
    /// in: `publisher/name` or `tag:<tag>`, without a range. It always wins.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Start from another agent's packages and defaults: `publisher/name`, or
    /// `publisher/name@<number>` for one published config. Without a number,
    /// its live one when you publish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends: Option<String>,
    /// Who pays for the model: `builder` or `person`, the one chatting.
    pub model_cost: ModelCost,
    /// Allowed catalog route ids in order, first is the default. Required for
    /// builder payment. Omit for person payment to use platform selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
    /// Requested per-user daily budget in USD for builder payment, greater
    /// than zero and at most 10000. Stored only, not enforced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_limit_usd: Option<f64>,
    /// Who may use the agent: `public` for anyone, `signed-in` for people with
    /// an account, `partner` for requests with the agent's access key or a user
    /// token its partner signed.
    pub audience: Audience,
    /// For a `partner` agent, the Ed25519 public key (base64url, 43 characters)
    /// that its users' tokens are signed with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_token_key: Option<String>,
    /// Websites that may embed the agent, each `https://host` with an optional
    /// port and no path. Empty means none, except that anyone may embed a
    /// `public` agent. Aomi's own chat always may.
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    /// How the agent connects to and creates wallets. Left out, it asks before
    /// every transaction.
    #[serde(default, deserialize_with = "WalletRules::read")]
    #[schemars(with = "WalletRules")]
    pub wallet_rules: WalletRules,
    /// How the agent answers on Telegram.
    #[serde(default)]
    pub telegram: Telegram,
    /// Chat commands that run one tool directly, without the model.
    #[serde(default)]
    pub shortcuts: Vec<Shortcut>,
    /// Whether the agent may hand parts of a task to helper agents. Off unless
    /// `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagents: Option<bool>,
    /// Whether the agent only reads. It then never prepares, signs or places
    /// anything, and cannot list a package that does.
    #[serde(default)]
    pub read_only: bool,
}

/// The host packages a read-only agent may not list (D18).
pub const READ_ONLY_OMITS: &[&str] = &["aomi/wallets", "aomi/swig"];

/// Who pays for the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ModelCost {
    /// You, the publisher.
    Builder,
    /// The person chatting.
    Person,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Audience {
    /// Anyone.
    Public,
    /// People with an account.
    SignedIn,
    /// Only a request with an access key for the agent, or a user token its
    /// partner signed (`user_token_key`).
    Partner,
}

/// How an agent connects to and creates wallets.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct WalletRules {
    /// Whether the agent's own wallet connections start in `ask` (the person
    /// approves each transaction) or `instant`.
    pub default: WalletMode,
    /// Whether each person gets a wallet made for this agent on first use.
    pub agent: bool,
    /// Sets only the default of `create`. Left out, it is the opposite of
    /// `agent`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub others: Option<bool>,
    /// Whether the agent's chats may create more wallets. Left out, it is
    /// `others`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create: Option<bool>,
    /// Whether the agent can never sign instantly, whatever `default` says.
    pub ask_only: bool,
}

impl WalletRules {
    fn read<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let mut table = serde_json::Map::deserialize(de)?;
        table.remove("families");
        Self::deserialize(serde_json::Value::Object(table)).map_err(serde::de::Error::custom)
    }
}

/// The lane an agent's wallet connections start in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum WalletMode {
    #[default]
    Ask,
    Instant,
}

/// How an agent answers on Telegram.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Telegram {
    /// Whether replies list the tools the agent used. Off unless `true`.
    pub show_tool_calls: bool,
    /// Whether and with which tools the agent answers in group chats.
    pub group: TelegramGroup,
}

/// Answering in group chats, off unless enabled.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct TelegramGroup {
    /// Whether the agent answers in groups. `true` needs `tools`.
    pub enabled: bool,
    /// The tools safe to use in front of a group: full tool names, `"web"`,
    /// `"evm-reads"`, `"svm-reads"`, or `"*"` for all.
    pub tools: Vec<String>,
}

/// A chat command that runs one tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Shortcut {
    /// The command people type, without the slash: `[a-z0-9_]`, at most 32
    /// characters, each once.
    pub command: String,
    /// The full name of the direct tool it runs, `<package>_<tool>`.
    pub tool: String,
}

/// What an agent publish needs from the database. Load it first; the
/// selection and the check do no I/O.
#[derive(Clone, Debug, Default)]
pub struct Listing {
    /// Every package the publishing builder may list, by `publisher/name`.
    pub packages: HashMap<String, Listable>,
    /// The config `extends` names: its number, packages and defaults.
    pub base: Option<(i32, Vec<String>, Vec<String>)>,
    /// The ranges that base config stored (its `versions`), kept for the
    /// ids it brings in.
    pub base_versions: BTreeMap<String, String>,
}

/// A package an agent may list, from its live release.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listable {
    /// Supported chains for a host package with no registry releases.
    pub chains: Vec<String>,
    /// The short names of its direct tools (`audience = direct`).
    pub direct: Vec<String>,
    /// `[package] tags`.
    pub tags: Vec<String>,
    /// One of its tools is marked `writes`, or has network hosts and no
    /// `writes` key.
    pub writes: bool,
    /// The releases a range may run: published ones that have been live at
    /// least once, the live one included. Empty for a host package, which
    /// takes no range.
    pub releases: Vec<ListedRelease>,
    /// The live release's number.
    pub live: Option<i32>,
}

/// One release of a [`Listable`] package a range may resolve to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedRelease {
    /// Supported chains from this release's stored manifest.
    pub chains: Vec<String>,
    pub number: i32,
    /// `0.0.<number>` for a release from before versioning.
    pub version: Version,
    pub verified: bool,
    /// Whether it has provenance: published with versioning.
    pub versioned: bool,
    /// As [`Listable::direct`], for this release.
    pub direct: Vec<String>,
    /// As [`Listable::writes`], for this release.
    pub writes: bool,
}

impl Listable {
    /// The release `range` runs ([`resolve`]); `None` when none matches.
    pub fn resolve(&self, range: &VersionReq, verified_only: bool) -> Option<&ListedRelease> {
        let candidates: Vec<Candidate<'_, ListedRelease>> = (self.releases.iter())
            .map(|release| Candidate {
                number: release.number,
                version: release.version.clone(),
                verified: release.verified,
                row: release,
            })
            .collect();
        let live = candidates.iter().find(|c| Some(c.number) == self.live);
        resolve(range, live, &candidates, verified_only).map(|c| c.row)
    }

    /// The live release, when it is among `releases`.
    fn live_release(&self) -> Option<&ListedRelease> {
        self.releases.iter().find(|r| Some(r.number) == self.live)
    }

    /// The tools of the release `range` picks, else the live release's.
    fn tools(&self, range: Option<&String>) -> (&[String], bool) {
        let picked = range
            .and_then(|range| VersionReq::parse(range).ok())
            .and_then(|range| self.resolve(&range, false));
        match picked {
            Some(release) => (&release.direct, release.writes),
            None => (&self.direct, self.writes),
        }
    }
}

impl RootManifest {
    /// Parses a project root `aomi.yaml`.
    pub fn parse(text: &str) -> Result<Self, ReleaseRejection> {
        let node =
            aomi_sandbox::yaml::load(text).map_err(|e| invalid(format!("aomi.yaml: {e}")))?;
        match crate::manifest::kind(&node).map_err(|e| invalid(format!("aomi.yaml: {e}")))? {
            crate::manifest::Kind::Project => {}
            crate::manifest::Kind::Package => {
                return Err(invalid(
                    "aomi.yaml: this is a package file (package:), not a project root (project:)"
                        .into(),
                ));
            }
        }
        let root: Self =
            aomi_sandbox::yaml::from_node(&node).map_err(|e| invalid(format!("aomi.yaml: {e}")))?;
        root.check()
    }

    /// Reads a 1.x project root `aomi.toml` (`[project]`, `[[packages]] path`,
    /// `[[agents]]`): what `migrate` converts from.
    pub fn from_toml_v1(text: &str) -> Result<Self, ReleaseRejection> {
        let mut value: toml::Value =
            toml::from_str(text).map_err(|e| invalid(format!("aomi.toml: {e}")))?;
        if let Some(packages) = value
            .get_mut("packages")
            .and_then(toml::Value::as_array_mut)
        {
            for entry in packages.iter_mut() {
                if let Some(path) = entry.get("path").cloned() {
                    *entry = path;
                }
            }
        }
        let root: Self = value
            .try_into()
            .map_err(|e: toml::de::Error| invalid(format!("aomi.toml: {e}")))?;
        root.check()
    }

    fn check(self) -> Result<Self, ReleaseRejection> {
        let root = self;
        if !is_name(&root.project.publisher) {
            return Err(invalid(format!(
                "publisher {:?} is not [a-z0-9-]",
                root.project.publisher
            )));
        }
        for (i, package) in root.packages.iter().enumerate() {
            check_path(&package.path).map_err(invalid)?;
            if root.packages[..i].iter().any(|p| p.path == package.path) {
                return Err(invalid(format!(
                    "package path {} is listed twice",
                    package.path
                )));
            }
        }
        for (i, agent) in root.agents.iter().enumerate() {
            if root.agents[..i].iter().any(|a| a.name == agent.name) {
                return Err(invalid(format!("agent {} is declared twice", agent.name)));
            }
        }
        Ok(root)
    }

    /// Agent `name` resolved: its voice read from `files` (root-relative
    /// path to text), names, chain selectors, ids, origins and shortcuts checked.
    pub fn agent(
        &self,
        name: &str,
        files: &BTreeMap<String, String>,
        supported: &[(&str, Family, Option<u64>)],
    ) -> Result<AgentConfig, ReleaseRejection> {
        self.agents
            .iter()
            .find(|agent| agent.name == name)
            .ok_or_else(|| invalid(format!("aomi.yaml declares no agent {name}")))?
            .clone()
            .resolve(&self.project.publisher, files, supported)
    }
}

impl AgentConfig {
    fn resolve(
        mut self,
        publisher: &str,
        files: &BTreeMap<String, String>,
        supported: &[(&str, Family, Option<u64>)],
    ) -> Result<Self, ReleaseRejection> {
        let name = self.name.clone();
        let fail = |message: String| invalid(format!("agent {name}: {message}"));
        if self.model_cost == ModelCost::Builder && self.models.is_none() {
            return Err(fail(
                "model_cost builder requires models, with the default first".into(),
            ));
        }
        if let Some(models) = &self.models {
            if models.is_empty() {
                return Err(fail(
                    "models must contain at least one catalog route id".into(),
                ));
            }
            for (index, id) in models.iter().enumerate() {
                if !matches!(id.split_once(':'), Some((provider, model)) if !provider.is_empty() && !model.is_empty())
                    || id.contains('*')
                    || id.contains(char::is_whitespace)
                    || models[..index].contains(id)
                {
                    return Err(fail(format!(
                        "models must contain distinct provider:model route ids, got {id:?}"
                    )));
                }
            }
        }
        if self.daily_limit_usd.is_some_and(|limit| {
            self.model_cost != ModelCost::Builder || !(limit > 0.0 && limit <= 10_000.0)
        }) {
            return Err(fail(
                "daily_limit_usd requires model_cost builder and a value above 0 and at most 10000"
                    .into(),
            ));
        }
        if !is_name(&self.name) {
            return Err(fail("name is not [a-z0-9-]".into()));
        }
        if self.display_name.trim().is_empty() {
            return Err(fail("display_name is empty".into()));
        }
        if let Some(path) = &self.voice {
            check_path(path).map_err(&fail)?;
            if !path.ends_with(".md") {
                return Err(fail(format!("voice {path} is not a .md file")));
            }
            let text = files
                .get(path)
                .ok_or_else(|| fail(format!("voice {path} is not among the files")))?;
            self.voice = Some(text.clone());
        }
        if let Some(chains) = &self.chains {
            if chains.is_empty() {
                return Err(fail(
                    "chains is empty; omit it to use the packages' chains".into(),
                ));
            }
            for chain in chains {
                if wildcard_family(chain).is_none()
                    && !supported.iter().any(|(name, ..)| name == chain)
                {
                    return Err(fail(format!("chain {chain} is not supported")));
                }
            }
        }
        if !self.versions.is_empty() {
            return Err(range_invalid(format!(
                "agent {name}: write ranges as publisher/name@range in packages, not in versions"
            )));
        }
        for (list, ranged) in [
            (&self.packages, true),
            (&self.defaults, true),
            (&self.exclude, false),
        ] {
            for (i, selector) in list.iter().enumerate() {
                let (target, range) = split_range(selector);
                if let Some(range) = range {
                    if !ranged || target.starts_with("tag:") {
                        return Err(range_invalid(format!(
                            "agent {name}: a tag: selector or exclude entry takes no version range ({selector})"
                        )));
                    }
                    if !is_id(target) || VersionReq::parse(range).is_err() {
                        return Err(range_invalid(format!(
                            "agent {name}: package \"{selector}\" is not publisher/name@<range>, such as alice/price@^1.4"
                        )));
                    }
                }
                let valid = match target.strip_prefix("tag:") {
                    Some(tag) => TAGS.contains(&tag),
                    None => is_id(target),
                };
                if !valid {
                    return Err(fail(format!(
                        "package {selector:?} is not publisher/name or tag:<{}>",
                        TAGS.join("|")
                    )));
                }
                if list[..i].iter().any(|s| split_range(s).0 == target) {
                    return Err(fail(format!("package {target} is listed twice")));
                }
            }
        }
        if let Some(extends) = &self.extends {
            let valid = match extends.split_once('@') {
                Some((id, number)) => is_id(id) && number.parse::<i32>().is_ok_and(|n| n > 0),
                None => is_id(extends),
            };
            if !valid {
                return Err(fail(format!(
                    "extends {extends:?} is not publisher/name[@number]"
                )));
            }
            if self
                .base()
                .is_some_and(|(id, _)| id == format!("{publisher}/{name}"))
            {
                return Err(fail("an agent cannot extend itself".into()));
            }
        }
        if (publisher, self.name.as_str()) == ("aomi", "main") {
            if self.read_only {
                return Err(fail("aomi/main cannot be read_only".into()));
            }
            if self.subagents == Some(false) {
                return Err(fail(
                    "aomi/main always delegates; subagents cannot be false".into(),
                ));
            }
        }
        if let Some(key) = &self.user_token_key {
            if self.audience != Audience::Partner {
                return Err(fail("user_token_key needs audience = \"partner\"".into()));
            }
            let base64url = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
            if key.len() != 43 || !key.bytes().all(base64url) {
                return Err(fail(
                    "user_token_key is not a base64url Ed25519 public key".into(),
                ));
            }
        }
        for origin in &self.allowed_origins {
            let host = origin
                .strip_prefix("https://")
                .or_else(|| origin.strip_prefix("http://"));
            if !host.is_some_and(|h| !h.is_empty() && !h.contains(['/', '?', '#', ' '])) {
                return Err(fail(format!(
                    "allowed origin {origin:?} is not scheme://host[:port]"
                )));
            }
        }
        if self.telegram.group.enabled && self.telegram.group.tools.is_empty() {
            return Err(fail(
                "telegram.group enabled needs `tools`: the tools safe in public chats (or \"*\")"
                    .into(),
            ));
        }
        let snake = |text: &str| {
            !text.is_empty()
                && text
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        for (i, shortcut) in self.shortcuts.iter().enumerate() {
            if !snake(&shortcut.command) || shortcut.command.len() > 32 {
                return Err(fail(format!(
                    "command {:?} is not [a-z0-9_], at most 32",
                    shortcut.command
                )));
            }
            if self.shortcuts[..i]
                .iter()
                .any(|s| s.command == shortcut.command)
            {
                return Err(fail(format!(
                    "command {} is declared twice",
                    shortcut.command
                )));
            }
            if !snake(&shortcut.tool) {
                return Err(fail(format!(
                    "tool {:?} is not a full tool name",
                    shortcut.tool
                )));
            }
        }
        Ok(self)
    }

    /// Wallet families in the effective chain scope. Call after selection
    /// when the written agent omits `chains`.
    pub fn wallet_families(&self) -> Vec<Family> {
        let chains = self.chains.as_deref().unwrap_or_default();
        [Family::Evm, Family::Svm]
            .into_iter()
            .filter(|f| chains.iter().any(|chain| family(chain) == Some(*f)))
            .collect()
    }

    /// The agent `extends` names and the config number written, if any.
    pub fn base(&self) -> Option<(&str, Option<i32>)> {
        let extends = self.extends.as_deref()?;
        Some(match extends.split_once('@') {
            Some((id, number)) => (id, number.parse().ok()),
            None => (extends, None),
        })
    }

    /// Resolves `extends` and the selectors against `listing`: the base's
    /// packages, then `packages` (ids, and tags over every listable
    /// package), less what `exclude` selects; the same for `defaults`, less
    /// `packages`. Both become those bare ids in order, `extends` names the
    /// config it pinned, and `versions` holds each registry id's range: the
    /// one written (`publisher/name@range`), else the one the base stored,
    /// else the default from its live release ([`default_range`]). Omitted
    /// `chains` become the union of the resolved releases' chains, sorted,
    /// each wildcard absorbing the names of its family.
    /// Returns the warnings an agent publish shows.
    pub fn select(&mut self, listing: &Listing) -> Result<Vec<String>, ReleaseRejection> {
        let mut written: BTreeMap<String, String> = BTreeMap::new();
        let mut matches = |selector: &String| match selector.strip_prefix("tag:") {
            Some(tag) => {
                let mut ids: Vec<String> = (listing.packages.iter())
                    .filter(|(_, package)| package.tags.iter().any(|t| t == tag))
                    .map(|(id, _)| id.clone())
                    .collect();
                ids.sort();
                ids
            }
            None => {
                let (id, range) = split_range(selector);
                if let Some(range) = range {
                    written.insert(id.to_owned(), range.to_owned());
                }
                vec![id.to_owned()]
            }
        };
        let (mut packages, mut defaults) = (Vec::new(), Vec::new());
        let mut kept = BTreeMap::new();
        if let Some((id, _)) = self.base() {
            let Some((number, listed, on)) = &listing.base else {
                return Err(invalid(format!(
                    "agent {}: extends {id}, which has no such config",
                    self.name
                )));
            };
            self.extends = Some(format!("{id}@{number}"));
            packages.extend(listed.iter().cloned());
            defaults.extend(on.iter().cloned());
            kept.clone_from(&listing.base_versions);
        }
        packages.extend(self.packages.iter().flat_map(&mut matches));
        defaults.extend(self.defaults.iter().flat_map(&mut matches));
        let mut taken: BTreeSet<String> = self.exclude.iter().flat_map(&mut matches).collect();
        packages.retain(|id| taken.insert(id.clone()));
        defaults.retain(|id| taken.insert(id.clone()));
        (self.packages, self.defaults) = (packages, defaults);

        let mut warnings = Vec::new();
        let mut versions = BTreeMap::new();
        let mut chains = Vec::new();
        for id in self.packages.iter().chain(&self.defaults) {
            let Some(package) = listing.packages.get(id) else {
                // `check` refuses it.
                continue;
            };
            let range = match (written.get(id), kept.get(id)) {
                (Some(range), _) | (None, Some(range)) => range.clone(),
                // A host package takes no range.
                (None, None) if package.releases.is_empty() => {
                    chains.extend(&package.chains);
                    continue;
                }
                (None, None) => match package.live_release() {
                    Some(live) => {
                        if !live.versioned {
                            warnings.push(format!(
                                "{id} has no versioned release yet; the agent follows its live release until you publish it again"
                            ));
                        }
                        default_range(&live.version, live.versioned)
                    }
                    None => "*".to_owned(),
                },
            };
            let req = VersionReq::parse(&range).map_err(|_| {
                range_invalid(format!(
                    "agent {}: package \"{id}@{range}\" is not publisher/name@<range>, such as alice/price@^1.4",
                    self.name
                ))
            })?;
            let Some(release) = package.resolve(&req, false) else {
                let live = package
                    .live_release()
                    .map_or_else(|| "none".to_owned(), |r| r.version.to_string());
                return Err(ReleaseRejection::new(
                    RejectionCode::RangeUnsatisfied,
                    format!(
                        "agent {}: {id}@{range} matches no promoted release (live is {live})",
                        self.name
                    ),
                ));
            };
            chains.extend(&release.chains);
            versions.insert(id.clone(), range);
        }
        if self.chains.is_none() {
            self.chains = Some(chain_scope(chains));
        }
        self.versions = versions;
        Ok(warnings)
    }

    /// The database cross-checks on the selected packages and defaults: each
    /// exists and may be listed, no two share a tool prefix, a read-only agent
    /// lists none of [`READ_ONLY_OMITS`] and none with a `writes` tool, and
    /// every shortcut names a direct tool of a listed package, the only tools
    /// a channel may call.
    pub fn check(&self, listing: &Listing) -> Result<(), ReleaseRejection> {
        let fail = |message: String| invalid(format!("agent {}: {message}", self.name));
        let mut tools = BTreeSet::new();
        let mut prefixes = BTreeMap::new();
        for id in self.packages.iter().chain(&self.defaults) {
            let package = (listing.packages.get(id))
                .ok_or_else(|| fail(format!("package {id} does not exist or cannot be listed")))?;
            if self.read_only && READ_ONLY_OMITS.contains(&id.as_str()) {
                return Err(fail(format!("a read_only agent cannot list {id}")));
            }
            if self.read_only && package.tools(self.versions.get(id)).1 {
                return Err(fail(format!(
                    "a read_only agent cannot list {id}: one of its tools writes, or reaches the network without `writes = false`"
                )));
            }
            let prefix = id
                .split_once('/')
                .map_or(id.as_str(), |(_, name)| name)
                .replace('-', "_");
            if let Some(other) = prefixes.insert(prefix.clone(), id) {
                return Err(fail(format!(
                    "packages {other} and {id} share the tool prefix {prefix}"
                )));
            }
            // A channel calls only what the person cannot turn off.
            if !self.packages.contains(id) {
                continue;
            }
            let (direct, _) = package.tools(self.versions.get(id));
            tools.extend(direct.iter().map(|tool| format!("{prefix}_{tool}")));
        }
        match self.shortcuts.iter().find(|s| !tools.contains(&s.tool)) {
            Some(shortcut) => Err(fail(format!(
                "shortcut {} calls {}, which is no direct tool of a listed package",
                shortcut.command, shortcut.tool
            ))),
            None => Ok(()),
        }
    }
}

/// A `publisher/name@range` selector split at its `@`.
fn split_range(selector: &str) -> (&str, Option<&str>) {
    match selector.split_once('@') {
        Some((id, range)) => (id, Some(range)),
        None => (selector, None),
    }
}

fn range_invalid(message: String) -> ReleaseRejection {
    ReleaseRejection::new(RejectionCode::RangeInvalid, message)
}

/// `publisher/name`.
fn is_id(id: &str) -> bool {
    id.split_once('/')
        .is_some_and(|(publisher, package)| is_name(publisher) && is_name(package))
}

fn invalid(message: String) -> ReleaseRejection {
    ReleaseRejection::new(RejectionCode::ManifestInvalid, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A root written in the 1.x TOML these cases were written in, read as
    /// the `aomi.yaml` the converter makes of it.
    fn parse_v1(toml: &str) -> Result<RootManifest, ReleaseRejection> {
        let yaml = crate::migrate::migrate_root(toml)
            .map(|m| m.yaml)
            .map_err(invalid)?;
        RootManifest::parse(&yaml)
    }

    #[test]
    fn a_root_is_project_packages_and_agents_with_strict_keys() {
        let yaml = "project:\n  publisher: alice\npackages: [packages/a, packages/b]\nagents:\n  - name: desk\n    display_name: Desk\n    model_cost: builder\n    models: [\"anthropic:claude-sonnet-5-5\"]\n    audience: public\n    packages: [\"alice/a@^1\"]\n    wallet_rules: { default: ask, agent: true }\n";
        let root = RootManifest::parse(yaml).unwrap();
        assert_eq!(root.project.publisher, "alice");
        let paths: Vec<&str> = root.packages.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(paths, ["packages/a", "packages/b"]);
        assert_eq!(root.agents[0].packages, ["alice/a@^1"]);
        assert!(root.agents[0].wallet_rules.agent);
        // Strict keys, both kinds refused, a package file refused here.
        let e = RootManifest::parse(
            &yaml.replace("  publisher: alice", "  publisher: alice\n  owner: x"),
        )
        .unwrap_err();
        assert!(e.message.contains("project.owner"), "{}", e.message);
        let both = format!("{yaml}package:\n  name: x\n");
        let e = RootManifest::parse(&both).unwrap_err();
        assert!(e.message.contains("not both"), "{}", e.message);
        let e = RootManifest::parse("package:\n  name: x\n").unwrap_err();
        assert!(e.message.contains("package file"), "{}", e.message);
        let e = RootManifest::parse(
            &yaml.replace("[packages/a, packages/b]", "[{ path: packages/a }]"),
        )
        .unwrap_err();
        assert!(
            e.message.starts_with("aomi.yaml: packages"),
            "{}",
            e.message
        );
        // Addresses quoted, as in a package file.
        let e = RootManifest::parse(&yaml.replace(
            "    audience: public\n",
            "    audience: public\n    user_token_key: 0xabc\n",
        ))
        .unwrap_err();
        assert!(e.message.contains("in quotes"), "{}", e.message);
    }

    #[test]
    fn the_converter_keeps_the_project() {
        let toml = "[project]\npublisher = \"alice\"\n\n[[packages]]\npath = \"packages/a\"\n\n[[agents]]\nname = \"desk\"\ndisplay_name = \"Desk\"\nchains = [\"evm\", \"solana\"]\npackages = [\"alice/a@^1.2\", \"tag:lending\"]\nmodel_cost = \"builder\"\nmodels = [\"anthropic:claude-sonnet-5-5\"]\naudience = \"public\"\n\n[agents.wallet_rules]\ndefault = \"ask\"\nfamilies = [\"svm\"]\n\n[agents.telegram]\nshow_tool_calls = true\n";
        let migration = crate::migrate::migrate_root(toml).unwrap();
        let after = RootManifest::parse(&migration.yaml).unwrap();
        assert_eq!(after, migration.before);
        assert_eq!(after, RootManifest::from_toml_v1(toml).unwrap());
        assert_eq!(
            after.agents[0].chains.as_deref().unwrap(),
            ["evm:*", "solana"]
        );
    }

    fn release(number: i32, version: &str, versioned: bool) -> ListedRelease {
        ListedRelease {
            chains: Vec::new(),
            number,
            version: Version::parse(version).unwrap(),
            verified: true,
            versioned,
            direct: vec![format!("quote_v{number}")],
            writes: false,
        }
    }

    fn listable(releases: Vec<ListedRelease>, live: Option<i32>) -> Listable {
        Listable {
            chains: Vec::new(),
            direct: vec!["quote".into()],
            tags: vec!["lending".into()],
            writes: false,
            releases,
            live,
        }
    }

    /// alice/price: 1.0.0, 1.4.0, 2.0.0 live; alice/old: a release from
    /// before versioning; alice/zero: 0.4.1; alice/tiny: a real 0.0.3;
    /// aomi/wallets: a host package.
    fn listing() -> Listing {
        let packages = HashMap::from([
            (
                "alice/price".to_owned(),
                listable(
                    vec![
                        release(1, "1.0.0", true),
                        release(2, "1.4.0", true),
                        release(3, "2.0.0", true),
                    ],
                    Some(3),
                ),
            ),
            (
                "alice/old".to_owned(),
                listable(vec![release(4, "0.0.4", false)], Some(4)),
            ),
            (
                "alice/zero".to_owned(),
                listable(vec![release(1, "0.4.1", true)], Some(1)),
            ),
            (
                "alice/tiny".to_owned(),
                listable(vec![release(3, "0.0.3", true)], Some(3)),
            ),
            ("aomi/wallets".to_owned(), Listable::default()),
        ]);
        Listing {
            packages,
            ..Listing::default()
        }
    }

    fn root(agent: &str) -> String {
        format!(
            "[project]\npublisher = \"alice\"\n\n[[agents]]\nname = \"a\"\ndisplay_name = \"A\"\nchains = [\"evm\"]\nmodel_cost = \"builder\"\nmodels = [\"anthropic:claude-sonnet-5-5\"]\naudience = \"public\"\n{agent}\n"
        )
    }

    fn agent(fields: &str) -> Result<AgentConfig, ReleaseRejection> {
        parse_v1(&root(fields))?.agent("a", &BTreeMap::new(), &crate::CHAINS)
    }

    fn refused(fields: &str) -> (RejectionCode, String) {
        let refusal = agent(fields).unwrap_err();
        (refusal.code, refusal.message)
    }

    #[test]
    fn model_policy() {
        let resolve = |cost: &str, fields: &str| {
            let source = root(fields)
                .replace("builder", cost)
                .replace("models = [\"anthropic:claude-sonnet-5-5\"]", "");
            parse_v1(&source)?.agent("a", &BTreeMap::new(), &crate::CHAINS)
        };
        assert!(resolve("person", "").unwrap().models.is_none());
        assert!(
            resolve("builder", "")
                .unwrap_err()
                .message
                .contains("models")
        );
        for cost in ["person", "builder"] {
            for list in ["[]", "['*']", "['p:*']", "['p:m', 'p:m']"] {
                assert!(resolve(cost, &format!("models = {list}")).is_err());
            }
            assert_eq!(
                resolve(cost, "models = ['p:z','p:a']")
                    .unwrap()
                    .models
                    .unwrap(),
                ["p:z", "p:a"]
            );
        }
        assert!(resolve("person", "daily_limit_usd = 5").is_err());
        for limit in [0.0, -1.0, 10001.0, f64::NAN, f64::INFINITY] {
            let mut root = parse_v1(&root("")).unwrap();
            root.agents[0].daily_limit_usd = Some(limit);
            assert!(root.agent("a", &BTreeMap::new(), &crate::CHAINS).is_err());
        }
        let config = agent("daily_limit_usd = 5").unwrap();
        assert_eq!(config.daily_limit_usd, Some(5.0));
        assert_eq!(
            serde_json::from_value::<AgentConfig>(serde_json::to_value(&config).unwrap()).unwrap(),
            config
        );
    }

    #[test]
    fn written_agent_scope_accepts_only_names_and_family_wildcards() {
        let config = |words: &str| {
            parse_v1(&root("").replace("[\"evm\"]", words))?.agent(
                "a",
                &BTreeMap::new(),
                &crate::CHAINS,
            )
        };
        for words in [
            r#"["base", "solana"]"#,
            r#"["evm:*", "svm:*"]"#,
            r#"["evm", "svm"]"#,
        ] {
            assert_eq!(
                config(words).unwrap().wallet_families(),
                [Family::Evm, Family::Svm]
            );
        }
        for words in [
            "[]",
            r#"["*"]"#,
            r#"["base:*"]"#,
            r#"["unknown"]"#,
            r#"["evm", "evm:*"]"#,
        ] {
            assert!(config(words).is_err(), "{words}");
        }
    }

    #[test]
    fn omitted_chains_follow_the_selected_releases_and_defaults() {
        let mut listing = listing();
        listing.base = Some((7, vec!["alice/price".into()], vec![]));
        listing
            .base_versions
            .insert("alice/price".into(), "^1".into());
        let price = listing.packages.get_mut("alice/price").unwrap();
        price.releases[1].chains = vec!["evm".into()];
        price.releases[2].chains = vec!["svm:*".into()];
        listing.packages.get_mut("alice/zero").unwrap().releases[0].chains = vec!["solana".into()];
        listing.packages.get_mut("alice/tiny").unwrap().releases[0].chains = vec!["svm:*".into()];
        listing.packages.get_mut("aomi/wallets").unwrap().chains = vec!["base".into()];

        let fields = r#"extends = "alice/base"
packages = ["aomi/wallets"]
defaults = ["tag:lending"]
exclude = ["alice/tiny"]"#;
        let text = root(fields).replace("chains = [\"evm\"]\n", "");
        let mut agent = parse_v1(&text)
            .unwrap()
            .agent("a", &BTreeMap::new(), &crate::CHAINS)
            .unwrap();
        assert_eq!(agent.chains, None);
        agent.select(&listing).unwrap();
        assert_eq!(agent.wallet_families(), [Family::Evm, Family::Svm]);
        assert_eq!(agent.chains.unwrap_or_default(), ["evm:*", "solana"]);
    }

    #[test]
    fn explicit_chains_win_and_old_wallet_families_are_ignored() {
        let mut listing = listing();
        listing.packages.get_mut("alice/price").unwrap().releases[2].chains = vec!["solana".into()];
        let mut config =
            agent("packages = [\"alice/price\"]\n[agents.wallet_rules]\nfamilies = [\"svm\"]")
                .unwrap();
        config.select(&listing).unwrap();
        assert_eq!(config.chains, Some(vec!["evm:*".into()]));
        assert_eq!(config.wallet_families(), [Family::Evm]);
        let mut stored = serde_json::to_value(&config).unwrap();
        assert!(stored["wallet_rules"].get("families").is_none());
        stored["chains"] = serde_json::json!(["evm"]);
        stored["wallet_rules"]["families"] = serde_json::json!(["svm"]);
        assert_eq!(
            serde_json::from_value::<AgentConfig>(stored).unwrap(),
            config
        );
    }

    #[test]
    fn a_chain_neutral_agent_stores_an_empty_scope() {
        let mut neutral = agent("").unwrap();
        neutral.chains = None;
        neutral.select(&listing()).unwrap();
        assert!(neutral.wallet_families().is_empty());
        let stored = serde_json::to_value(&neutral).unwrap();
        assert_eq!(stored["chains"], serde_json::json!([]));
        assert_eq!(
            serde_json::from_value::<AgentConfig>(stored).unwrap(),
            neutral
        );
    }

    #[test]
    fn ranges_parse_where_they_may_be_written() {
        let config = agent(
            "packages = [\"alice/price@^1.4\", \"alice/old\", \"tag:lending\"]\ndefaults = [\"alice/zero@~0.4\"]",
        )
        .unwrap();
        assert_eq!(config.packages[0], "alice/price@^1.4");
        assert_eq!(
            refused("packages = [\"tag:lending@^1\"]"),
            (
                RejectionCode::RangeInvalid,
                "agent a: a tag: selector or exclude entry takes no version range (tag:lending@^1)"
                    .into()
            )
        );
        assert_eq!(
            refused("exclude = [\"alice/price@^1\"]"),
            (
                RejectionCode::RangeInvalid,
                "agent a: a tag: selector or exclude entry takes no version range (alice/price@^1)"
                    .into()
            )
        );
        assert_eq!(
            refused("packages = [\"alice/price@latest\"]"),
            (
                RejectionCode::RangeInvalid,
                "agent a: package \"alice/price@latest\" is not publisher/name@<range>, such as alice/price@^1.4".into()
            )
        );
        assert_eq!(
            refused("packages = [\"alice/price\"]\nversions = { \"alice/price\" = \"^1\" }"),
            (
                RejectionCode::RangeInvalid,
                "agent a: write ranges as publisher/name@range in packages, not in versions".into()
            )
        );
        assert_eq!(
            refused("packages = [\"alice/price@^1\", \"alice/price\"]").1,
            "agent a: package alice/price is listed twice"
        );
    }

    #[test]
    fn select_fills_written_and_default_ranges() {
        let mut config = agent(
            "packages = [\"alice/price@^1.4\", \"alice/old\", \"aomi/wallets\"]\ndefaults = [\"alice/zero\", \"alice/tiny\"]",
        )
        .unwrap();
        let warnings = config.select(&listing()).unwrap();
        assert_eq!(
            config.packages,
            ["alice/price", "alice/old", "aomi/wallets"]
        );
        assert_eq!(config.defaults, ["alice/zero", "alice/tiny"]);
        let versions: Vec<(&str, &str)> = (config.versions.iter())
            .map(|(id, range)| (id.as_str(), range.as_str()))
            .collect();
        assert_eq!(
            versions,
            [
                ("alice/old", "*"),
                ("alice/price", "^1.4"),
                ("alice/tiny", "=0.0.3"),
                ("alice/zero", "^0.4"),
            ]
        );
        assert_eq!(
            warnings,
            [
                "alice/old has no versioned release yet; the agent follows its live release until you publish it again"
            ]
        );
        // Stored, the ranges round-trip; a config without them reads.
        let stored: AgentConfig =
            serde_json::from_value(serde_json::to_value(&config).unwrap()).unwrap();
        assert_eq!(stored.versions, config.versions);
        let mut old = serde_json::to_value(&config).unwrap();
        old.as_object_mut().unwrap().remove("versions");
        let old: AgentConfig = serde_json::from_value(old).unwrap();
        assert!(old.versions.is_empty());

        // The check reads the tools of the release each range runs: ^1.4
        // runs 1.4.0 (release 2), not live 2.0.0.
        let mut shortcut = agent(
            "packages = [\"alice/price@^1\"]\nshortcuts = [{ command = \"q\", tool = \"price_quote_v2\" }]",
        )
        .unwrap();
        shortcut.select(&listing()).unwrap();
        assert_eq!(shortcut.versions["alice/price"], "^1");
        shortcut.check(&listing()).unwrap();
        // Defaulted to ^2 (live 2.0.0): release 3's tools.
        let mut live = agent(
            "packages = [\"alice/price\"]\nshortcuts = [{ command = \"q\", tool = \"price_quote_v3\" }]",
        )
        .unwrap();
        live.select(&listing()).unwrap();
        assert_eq!(live.versions["alice/price"], "^2");
        live.check(&listing()).unwrap();
    }

    #[test]
    fn a_tag_and_a_base_bring_ids_in_with_their_ranges() {
        let mut listing = listing();
        listing.base = Some((7, vec!["alice/price".into()], vec![]));
        listing.base_versions = BTreeMap::from([("alice/price".into(), "^1".into())]);
        let mut config = agent("extends = \"bob/base\"\npackages = [\"tag:lending\"]").unwrap();
        config.select(&listing).unwrap();
        assert_eq!(config.extends.as_deref(), Some("bob/base@7"));
        // The base's range is kept; tag-selected ids get the default.
        assert_eq!(config.versions["alice/price"], "^1");
        assert_eq!(config.versions["alice/zero"], "^0.4");
        assert_eq!(config.versions["alice/tiny"], "=0.0.3");
        // A range written here wins over the base's.
        let mut config = agent("extends = \"bob/base\"\npackages = [\"alice/price@^2\"]").unwrap();
        config.select(&listing).unwrap();
        assert_eq!(config.versions["alice/price"], "^2");
    }

    #[test]
    fn a_range_no_promoted_release_matches_is_refused() {
        let mut config = agent("packages = [\"alice/price@^3\"]").unwrap();
        let refused = config.select(&listing()).unwrap_err();
        assert_eq!(refused.code, RejectionCode::RangeUnsatisfied);
        assert_eq!(
            refused.message,
            "agent a: alice/price@^3 matches no promoted release (live is 2.0.0)"
        );
        let mut listing = listing();
        listing.packages.get_mut("alice/price").unwrap().live = None;
        let mut config = agent("packages = [\"alice/price@^1.9\"]").unwrap();
        let refused = config.select(&listing).unwrap_err();
        assert_eq!(
            refused.message,
            "agent a: alice/price@^1.9 matches no promoted release (live is none)"
        );
    }
}
