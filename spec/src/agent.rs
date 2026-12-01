//! The repo's root `aomi.toml`: `[project]`, `[[packages]]` and `[[agents]]`.
//! Unknown keys are errors. [`RootManifest::agent`] resolves one agent to the
//! [`AgentConfig`] stored in `agent_configs.config`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use aomi_sandbox::Family;
use serde::{Deserialize, Serialize};

use crate::vocabulary::TAGS;
use crate::{RejectionCode, ReleaseRejection, check_path, is_name};

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootManifest {
    pub project: Project,
    #[serde(default)]
    pub packages: Vec<RootPackage>,
    #[serde(default)]
    pub agents: Vec<AgentConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub publisher: String,
}

/// One `[[packages]]` entry: a package folder, relative to the root.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootPackage {
    pub path: String,
}

/// One agent. As written in `[[agents]]`, `voice` is a markdown path;
/// resolved, it is the markdown text. `chains` are stored as written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    pub name: String,
    pub display_name: String,
    pub voice: Option<String>,
    pub chains: Vec<String>,
    /// `publisher/name` ids and `tag:<tag>` selectors; stored, the ids
    /// [`AgentConfig::select`] resolved.
    #[serde(default)]
    pub packages: Vec<String>,
    /// Ids and `tag:` selectors on in the agent's chats until the person
    /// turns one off; stored as `packages` is, less what it selects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub defaults: Vec<String>,
    /// Ids and `tag:` selectors taken out of what `packages`, `defaults` and
    /// `extends` select: exclude wins.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// `publisher/name[@number]`: start from that agent's packages and
    /// defaults at that config, its live one at publish when no number is written. Stored
    /// with the number it pinned (D12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends: Option<String>,
    pub model_cost: ModelCost,
    pub audience: Audience,
    /// A partner agent's Ed25519 public key (base64url, 32 bytes): the key
    /// its users' tokens are signed with (D11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_token_key: Option<String>,
    /// Third-party browser origins that may embed the agent; empty means
    /// none. Aomi's own portal is always admitted. Requests without an
    /// `Origin` are not browsers and are not checked.
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    #[serde(default)]
    pub wallet_rules: WalletRules,
    #[serde(default)]
    pub telegram: Telegram,
    #[serde(default)]
    pub shortcuts: Vec<Shortcut>,
    /// May delegate to task children. Off unless set; `aomi/main` always
    /// delegates (D9), and `false` there is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagents: Option<bool>,
    /// Never stages, signs or writes, and lists none of [`READ_ONLY_OMITS`]
    /// and no package with a `writes` tool.
    #[serde(default)]
    pub read_only: bool,
}

/// The host packages a read-only agent may not list (D18).
pub const READ_ONLY_OMITS: &[&str] = &["aomi/wallets", "aomi/swig"];

/// Who pays for the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelCost {
    Builder,
    Person,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Audience {
    Public,
    SignedIn,
    /// Only a request with an access key for the agent, or a user token its
    /// partner signed (`user_token_key`).
    Partner,
}

/// `[agents.wallet_rules]`, the old `[wallets]` (its `suggest` is `default`).
/// Missing keys keep the old defaults: Ask, both families, no agent wallet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WalletRules {
    /// The lane the agent's own connections start in.
    pub default: WalletMode,
    pub families: Vec<Family>,
    /// Make an agent wallet per user on first use.
    pub agent: bool,
    /// Only the default of `create`; missing means `!agent`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub others: Option<bool>,
    /// May the agent's chats create more wallets; missing means `others`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create: Option<bool>,
    /// Never Instant.
    pub ask_only: bool,
}

impl Default for WalletRules {
    fn default() -> Self {
        Self {
            default: WalletMode::Ask,
            families: vec![Family::Evm, Family::Svm],
            agent: false,
            others: None,
            create: None,
            ask_only: false,
        }
    }
}

/// The lane an agent's wallet connections start in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WalletMode {
    #[default]
    Ask,
    Instant,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Telegram {
    pub show_tool_calls: bool,
    pub group: TelegramGroup,
}

/// `[agents.telegram.group]`: answer in group chats with only `tools`. Off
/// unless enabled.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TelegramGroup {
    pub enabled: bool,
    /// Tools by name or `"*"`, plus `"web"`, `"evm-reads"`, `"svm-reads"`.
    pub tools: Vec<String>,
}

/// A Telegram command that calls one tool by its full `<package>_<tool>` name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shortcut {
    pub command: String,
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
}

/// A package an agent may list, from its live release.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listable {
    /// The short names of its direct tools (`audience = direct`).
    pub direct: Vec<String>,
    /// `[package] tags`.
    pub tags: Vec<String>,
    /// One of its tools is marked `writes`, or has network hosts and no
    /// `writes` key.
    pub writes: bool,
}

impl RootManifest {
    pub fn parse(text: &str) -> Result<Self, ReleaseRejection> {
        let root: Self = toml::from_str(text).map_err(|e| invalid(format!("aomi.toml: {e}")))?;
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
    /// path to text), each chain a family word or one of `supported` (the
    /// registry's [`CHAINS`]), names, ids, origins and shortcuts checked.
    pub fn agent(
        &self,
        name: &str,
        files: &BTreeMap<String, String>,
        supported: &[(&str, Family, Option<u64>)],
    ) -> Result<AgentConfig, ReleaseRejection> {
        self.agents
            .iter()
            .find(|agent| agent.name == name)
            .ok_or_else(|| invalid(format!("aomi.toml declares no agent {name}")))?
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
        if self.chains.is_empty() {
            return Err(fail("chains is empty".into()));
        }
        for (i, chain) in self.chains.iter().enumerate() {
            let known = matches!(chain.as_str(), "evm" | "svm")
                || supported.iter().any(|(name, ..)| name == chain);
            if !known {
                return Err(fail(format!("chain {chain} is not supported")));
            }
            if self.chains[..i].contains(chain) {
                return Err(fail(format!("chain {chain} is listed twice")));
            }
        }
        for list in [&self.packages, &self.defaults, &self.exclude] {
            for (i, selector) in list.iter().enumerate() {
                let valid = match selector.strip_prefix("tag:") {
                    Some(tag) => TAGS.contains(&tag),
                    None => is_id(selector),
                };
                if !valid {
                    return Err(fail(format!(
                        "package {selector:?} is not publisher/name or tag:<{}>",
                        TAGS.join("|")
                    )));
                }
                if list[..i].contains(selector) {
                    return Err(fail(format!("package {selector} is listed twice")));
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
    /// `packages`. Both become those ids in order, and `extends` names the
    /// config it pinned.
    pub fn select(&mut self, listing: &Listing) -> Result<(), ReleaseRejection> {
        let matches = |selector: &String| match selector.strip_prefix("tag:") {
            Some(tag) => {
                let mut ids: Vec<String> = (listing.packages.iter())
                    .filter(|(_, package)| package.tags.iter().any(|t| t == tag))
                    .map(|(id, _)| id.clone())
                    .collect();
                ids.sort();
                ids
            }
            None => vec![selector.clone()],
        };
        let (mut packages, mut defaults) = (Vec::new(), Vec::new());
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
        }
        packages.extend(self.packages.iter().flat_map(matches));
        defaults.extend(self.defaults.iter().flat_map(matches));
        let mut taken: BTreeSet<String> = self.exclude.iter().flat_map(matches).collect();
        packages.retain(|id| taken.insert(id.clone()));
        defaults.retain(|id| taken.insert(id.clone()));
        (self.packages, self.defaults) = (packages, defaults);
        Ok(())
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
            if self.read_only && package.writes {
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
            tools.extend(package.direct.iter().map(|tool| format!("{prefix}_{tool}")));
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

/// `publisher/name`.
fn is_id(id: &str) -> bool {
    id.split_once('/')
        .is_some_and(|(publisher, package)| is_name(publisher) && is_name(package))
}

fn invalid(message: String) -> ReleaseRejection {
    ReleaseRejection::new(RejectionCode::ManifestInvalid, message)
}
