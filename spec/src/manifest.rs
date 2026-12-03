//! A package folder's whole `aomi.toml` (CONTRACT.md §8). The host-enforced
//! part is the sandbox's [`PackageConfig`]; this adds the Library card, skills
//! and guards, and checks the file against the bundle it ships in.

use std::collections::{BTreeMap, BTreeSet};

use aomi_sandbox::{Limits, PackageConfig, SecretOwner, SignatureKind};
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::display::{Grammar, ToolDisplay};
use crate::guards::Catalogue;
use crate::icon::{Icon, check_icon};
use crate::onchain::{Contract, DESCRIPTOR, Descriptor, TokenEntry};
use crate::provenance::PROVENANCE;
use crate::version::{parse_engine, parse_version};
use crate::vocabulary::{
    CHAINS, TAGS, canonical_chain, chains_schema, family, read_chains, wildcard_family, word,
};
use crate::{RejectionCode, ReleaseRejection, check_path, is_name};

pub(crate) const MANIFEST: &str = "aomi.toml";
pub(crate) const COMPONENT: &str = "package.wasm";
/// The names `[package] engine` had before versioning, each read in stored
/// releases only as `engine = "^<N>.0"`: `world` (SDK 8 before versioning)
/// and `contract` (before SDK 8).
const OLD_ENGINE_KEYS: [&str; 2] = ["world", "contract"];

#[derive(Clone, Debug)]
pub struct PackageManifest {
    pub config: PackageConfig,
    /// The Library name, `[package] name` when unset.
    pub display_name: Option<String>,
    pub description: String,
    /// Path of the Library icon in the bundle: an SVG [`check_icon`] accepts.
    pub icon: Option<String>,
    /// `[package] version`; `None` only in a release stored before
    /// versioning, whose row's number stands in (`0.0.<number>`).
    pub version: Option<semver::Version>,
    /// `[package] engine`, or `^N.0` read from a stored `world`/`contract`:
    /// the `aomi:package` versions the package works with.
    pub engine: semver::VersionReq,
    /// The text of `engine` as written (or `^N.0` for an old key).
    pub engine_text: String,
    /// `Some("world")` / `Some("contract")` when `engine` came from that
    /// stored key: the release still reads, unchanged; packing and the
    /// release check refuse it, so nothing new is written so.
    pub old_engine_key: Option<&'static str>,
    /// Chain words from [`CHAINS`]; `None` for a chain-neutral package.
    pub chains: Option<Vec<String>>,
    /// Words from [`TAGS`].
    pub tags: Vec<String>,
    pub skills: Vec<Skill>,
    /// Path of `guards.json` in the bundle (GUARDS.md §3).
    pub guards: Option<String>,
    /// `[onchain.<label>]` sections, by label (D2), with those of the
    /// `[package] onchain` file.
    pub onchain: BTreeMap<String, Contract>,
    /// `[package] onchain`: the file more `[onchain]` sections are in.
    pub onchain_file: Option<String>,
    /// The file as written, as JSON, with the default `chains` and the
    /// `[package] onchain` file's sections in `onchain` (and no `[package]
    /// onchain`): the release row's manifest.
    pub json: Value,
}

/// One `[package] skills` entry: a markdown file in the bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Skill {
    pub id: String,
    pub path: String,
    pub description: String,
}

/// The keys the sandbox does not read.
#[derive(Deserialize, JsonSchema)]
struct Card {
    package: CardInfo,
    #[serde(default)]
    onchain: BTreeMap<String, Contract>,
}

#[derive(Deserialize, JsonSchema)]
struct CardInfo {
    /// The Library name, at most 40 characters; `name` when unset.
    display_name: Option<String>,
    /// One line for the Library card.
    description: String,
    /// A square SVG drawn in `currentColor`.
    icon: Option<String>,
    /// The package's semver version, e.g. 1.4.0; the same version cannot be
    /// published twice.
    #[serde(rename = "version")]
    #[schemars(required)]
    _version: Option<String>,
    /// The aomi:package versions it works with, e.g. ^1.0.
    #[serde(rename = "engine")]
    #[schemars(required)]
    _engine: Option<String>,
    /// Chain names or family wildcards (`evm:*`, `svm:*`). Defaults to the
    /// chains with an onchain address, or none for a chain-neutral package.
    #[serde(default, deserialize_with = "read_chains")]
    #[schemars(schema_with = "chains_schema")]
    chains: Option<Vec<String>>,
    /// What the package is for, from a fixed list.
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    skills: Vec<Skill>,
    /// Path of `guards.json`.
    guards: Option<String>,
    /// Path of a TOML file of more `[onchain.<label>]` sections, such as
    /// `onchain.toml`, read as if written here.
    #[serde(rename = "onchain")]
    _onchain: Option<String>,
}

impl PackageManifest {
    /// The JSON Schema of a project or package `aomi.toml`, for editors: the
    /// sandbox's keys and the rest, each from its Rust types.
    pub fn schema() -> Value {
        let mut generator = SchemaSettings::draft07().into_generator();
        let config = generator.subschema_for::<PackageConfig>();
        let card = generator.subschema_for::<Card>();
        let root = generator.subschema_for::<crate::RootManifest>();
        json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "title": "aomi.toml",
            "oneOf": [root, { "allOf": [config, card] }],
            "definitions": generator.take_definitions(true),
        })
    }

    /// The `[package] name` of an `aomi.toml`, read alone: what finds a
    /// package before packing it checks the rest.
    pub fn name(text: &str) -> Result<String, ReleaseRejection> {
        #[derive(Deserialize)]
        struct Named {
            package: Name,
        }
        #[derive(Deserialize)]
        struct Name {
            name: String,
        }
        let named: Named = toml::from_str(text).map_err(|e| invalid(format!("{MANIFEST}: {e}")))?;
        Ok(named.package.name)
    }

    /// Reads an `aomi.toml` without a `[package] onchain` file.
    pub fn parse(text: &str) -> Result<Self, ReleaseRejection> {
        Self::parse_in(text, &|_| None)
    }

    /// Reads an `aomi.toml` whose `[package] onchain` file `file` gives (by
    /// path, `None` when it is missing): its folder's or bundle's.
    pub fn parse_in(
        text: &str,
        file: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Result<Self, ReleaseRejection> {
        let mut value: toml::Value =
            toml::from_str(text).map_err(|e| invalid(format!("{MANIFEST}: {e}")))?;
        let included = (value.get("package").and_then(|p| p.get("onchain")))
            .map(|path| path.as_str().map(str::to_owned))
            .map(|path| {
                path.ok_or_else(|| invalid("[package] onchain is a path, such as \"onchain.toml\""))
            })
            .transpose()?;
        if let Some(path) = &included {
            include(&mut value, path, file)?;
        }
        let mut manifest = Self::read(value)?;
        manifest.onchain_file = included;
        Ok(manifest)
    }

    /// The manifest a release row stores (its [`PackageManifest::json`]).
    pub fn stored(json: &Value) -> Result<Self, ReleaseRejection> {
        fn toml(json: &Value) -> Option<toml::Value> {
            Some(match json {
                Value::Null => return None,
                Value::Bool(b) => toml::Value::Boolean(*b),
                Value::Number(n) => match n.as_i64() {
                    Some(i) => toml::Value::Integer(i),
                    None => toml::Value::Float(n.as_f64()?),
                },
                Value::String(s) => toml::Value::String(s.clone()),
                Value::Array(items) => toml::Value::Array(items.iter().filter_map(toml).collect()),
                Value::Object(map) => toml::Value::Table(
                    map.iter()
                        .filter_map(|(k, v)| Some((k.clone(), toml(v)?)))
                        .collect(),
                ),
            })
        }
        let value = toml(json).ok_or_else(|| invalid(format!("{MANIFEST}: not a table")))?;
        Self::read(value)
    }

    fn read(value: toml::Value) -> Result<Self, ReleaseRejection> {
        let invalid = |e: toml::de::Error| invalid(format!("{MANIFEST}: {e}"));
        // `version`, `engine` and their old keys are read here, with their
        // own refusals; the card reads the rest.
        let mut card = value.clone();
        let mut take = |key: &str| {
            let package = card.get_mut("package")?.as_table_mut()?;
            package.remove(key)
        };
        let version = take("version");
        let engine = take("engine");
        let old: Vec<(&'static str, toml::Value)> = OLD_ENGINE_KEYS
            .into_iter()
            .filter_map(|key| Some((key, take(key)?)))
            .collect();
        let text = |value: &toml::Value| match value {
            toml::Value::String(text) => text.trim().to_owned(),
            other => other.to_string(),
        };
        let version = version.map(|v| parse_version(&text(&v))).transpose()?;
        let (engine_text, old_engine_key) = match (engine, old.first()) {
            (Some(_), Some((key, _))) => {
                return Err(self::invalid(format!(
                    "[package] engine replaces {key}; write engine only"
                )));
            }
            (Some(engine), None) => (text(&engine), None),
            (None, Some((key, old))) => match old.as_integer() {
                Some(major) if major >= 0 => (format!("^{major}.0"), Some(*key)),
                _ => {
                    return Err(self::invalid(format!(
                        "[package] {key} is not a whole number"
                    )));
                }
            },
            (None, None) => {
                return Err(ReleaseRejection::new(
                    RejectionCode::EngineInvalid,
                    "[package] engine is required: write engine = \"^1.0\"",
                ));
            }
        };
        let engine = parse_engine(&engine_text)?;
        let Card { package, onchain } = card.try_into().map_err(invalid)?;
        let mut value = value;
        if let Some(package) = value.get_mut("package").and_then(toml::Value::as_table_mut) {
            package.remove("onchain");
        }
        if let Some(label) = onchain.keys().find(|l| !is_name(l) || *l == "wallet") {
            return Err(self::invalid(format!(
                "[onchain.{label}] the label must be [a-z0-9-] and not wallet"
            )));
        }
        if onchain.contains_key("nonzero") {
            return Err(self::invalid("[onchain.nonzero] nonzero is reserved"));
        }
        let mut json = serde_json::to_value(&value).map_err(|e| self::invalid(e.to_string()))?;
        // D19: without `chains`, a package's chains are its `[onchain]`
        // address keys, in the release row's manifest too.
        let chains = package.chains.or_else(|| {
            let keys: BTreeSet<&String> = onchain.values().flat_map(|c| c.address.keys()).collect();
            (!keys.is_empty()).then(|| keys.into_iter().cloned().collect())
        });
        if let Some(chains) = &chains {
            json["package"]["chains"] = json!(chains);
        }
        Ok(Self {
            config: value.try_into().map_err(invalid)?,
            display_name: package.display_name,
            description: package.description,
            icon: package.icon,
            version,
            engine,
            engine_text,
            old_engine_key,
            chains,
            tags: package.tags,
            skills: package.skills,
            guards: package.guards,
            onchain,
            onchain_file: None,
            json,
        })
    }

    /// The bundle members the file declares, itself included: its assets,
    /// the generated `provenance.json` and, with `[onchain]`, each interface
    /// file and the compiled `descriptor.json`. The component is optional: a
    /// package without one has no tools.
    pub fn members(&self) -> BTreeSet<String> {
        let mut members = BTreeSet::from([MANIFEST.to_owned(), PROVENANCE.to_owned()]);
        members.extend(self.assets().map(str::to_owned));
        if !self.onchain.is_empty() {
            members.insert(DESCRIPTOR.to_owned());
            members.extend(
                self.onchain
                    .iter()
                    .filter_map(|(label, contract)| contract.interface(label)),
            );
        }
        members
    }

    /// The declared members the bundle may lack: `provenance.json` (a
    /// release stored before versioning has none; the release check
    /// requires it) and the interfaces of entries that are only an address,
    /// unless an asset.
    pub(crate) fn optional(&self) -> BTreeSet<String> {
        let mut optional: BTreeSet<String> = (self.onchain.iter())
            .filter(|(_, contract)| contract.address_only())
            .filter_map(|(label, contract)| contract.interface(label))
            .collect();
        optional.insert(PROVENANCE.to_owned());
        for path in self.assets() {
            optional.remove(path);
        }
        optional
    }

    /// The `[onchain]` sections resolved against their interfaces in
    /// `members`; `None` without any.
    pub(crate) fn descriptor(
        &self,
        members: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Option<Descriptor>, ReleaseRejection> {
        if self.onchain.is_empty() {
            return Ok(None);
        }
        self.check_features()?;
        let chains = self.chains.as_deref().unwrap_or_default();
        Descriptor::compile(&self.onchain, chains, members, self.grammar())
            .map(Some)
            .map_err(invalid)
    }

    /// The icon, skill, guards and `[package] onchain` paths, then every
    /// other icon.
    fn assets(&self) -> impl Iterator<Item = &str> {
        self.icon
            .as_deref()
            .into_iter()
            .chain(self.skills.iter().map(|skill| skill.path.as_str()))
            .chain(self.guards.as_deref())
            .chain(self.onchain_file.as_deref())
            .chain(self.icons().map(|(icon, _)| icon))
    }

    /// The contract, token and tool icons (CONTRACT.md §17), each with its
    /// role.
    fn icons(&self) -> impl Iterator<Item = (&str, Icon)> {
        fn own(c: &Contract) -> Option<&str> {
            match &c.token {
                Some(TokenEntry::Own(own)) => own.icon.as_deref(),
                _ => None,
            }
        }
        (self.onchain.values())
            .flat_map(|c| {
                let contract = c.icon.as_deref().map(|icon| (icon, Icon::Mark));
                contract
                    .into_iter()
                    .chain(own(c).map(|icon| (icon, Icon::Token)))
            })
            .chain(
                (self.config.tools.values()).filter_map(|t| Some((t.icon.as_deref()?, Icon::Mark))),
            )
    }

    /// `[tools.<short>]` title, icon, group and `writes = true`.
    pub fn tool_display(&self, short: &str) -> ToolDisplay {
        let tool = self.config.tools.get(short);
        ToolDisplay {
            title: tool.and_then(|t| t.title.clone()),
            icon: tool.and_then(|t| t.icon.clone()),
            group: tool.and_then(|t| t.group.clone()),
            writes: tool.is_some_and(|t| t.writes == Some(true)),
        }
    }

    /// The title grammar of `engine`: 1.0's while a 1.0 host could run the
    /// release.
    pub(crate) fn grammar(&self) -> Grammar {
        match crate::version::admits_below(&self.engine, &semver::Version::new(1, 1, 0)) {
            true => Grammar::V1_0,
            false => Grammar::V1_1,
        }
    }

    /// The first key `aomi:package` 1.0 does not have, as written
    /// (CONTRACT.md §17): even `account = false` or `amounts = {}`.
    fn display_key(&self) -> Option<String> {
        if self.onchain_file.is_some() {
            return Some("[package] onchain".into());
        }
        let sections = |key: &str| self.json[key].as_object().into_iter().flatten();
        for (label, section) in sections("onchain") {
            let key = ["name", "icon", "token", "account", "amounts", "tokens"]
                .into_iter()
                .find(|key| section.get(key).is_some());
            if let Some(key) = key {
                return Some(format!("[onchain.{label}] {key}"));
            }
        }
        for (label, c) in &self.onchain {
            if let Some(read) = c.title.keys().find(|t| !c.write.contains(t)) {
                return Some(format!("[onchain.{label}] title of a read, {read}"));
            }
        }
        for (name, section) in sections("tools") {
            if let Some(key) = ["title", "icon", "group"]
                .into_iter()
                .find(|key| section.get(key).is_some())
            {
                return Some(format!("[tools.{name}] {key}"));
            }
        }
        None
    }

    /// No 1.1 key under an engine a 1.0 host could run.
    fn check_features(&self) -> Result<(), ReleaseRejection> {
        match self
            .display_key()
            .filter(|_| self.grammar() == Grammar::V1_0)
        {
            Some(key) => Err(self.needs_1_1(&key)),
            None => Ok(()),
        }
    }

    /// The refusal of a 1.1 feature, `key`, under an engine a 1.0 host
    /// could run.
    pub(crate) fn needs_1_1(&self, key: &str) -> ReleaseRejection {
        ReleaseRejection::new(
            RejectionCode::EngineInvalid,
            format!(
                "{key} needs aomi:package 1.1, and engine {} admits 1.0: write engine = \"^1.1\"",
                self.engine_text
            ),
        )
    }

    /// What a release packed or published now must say: `engine`, not an
    /// old key, and a `version`. Only stored releases read without them.
    pub(crate) fn new_release(&self) -> Result<(), ReleaseRejection> {
        match self.old_engine_key {
            Some("contract") => {
                return Err(invalid(
                    "[package] contract is the name before SDK 8; write engine = \"^1.0\" and a version",
                ));
            }
            Some(key) => {
                return Err(invalid(format!(
                    "[package] {key} is the name before SDK 8 versioning; write engine = \"^1.0\" and a version"
                )));
            }
            None => {}
        }
        match self.version {
            Some(_) => Ok(()),
            None => Err(ReleaseRejection::new(
                RejectionCode::VersionInvalid,
                "[package] version is required: write version = \"1.0.0\"",
            )),
        }
    }

    /// Checks the file alone and then against the bundle's `members`, which
    /// must be exactly the declared ones, `descriptor.json` the one the file
    /// compiles to. Returns that descriptor.
    pub(crate) fn validate(
        &self,
        members: &BTreeMap<String, Vec<u8>>,
        catalogue: &dyn Catalogue,
    ) -> Result<Option<Descriptor>, ReleaseRejection> {
        // The imports are held against `engine` when the component is
        // checked; opening needs only that this host serves the range.
        crate::version::check_engine(&self.engine, &self.engine_text, &[])?;
        self.check_features()?;
        self.config
            .validate()
            .map_err(|e| invalid(e.message.clone()))?;
        if self.description.trim().is_empty() {
            return Err(invalid("[package] description is empty"));
        }
        if let Some(name) = &self.display_name
            && (!(1..=40).contains(&name.chars().count())
                || name.trim() != name
                || name.chars().any(char::is_control))
        {
            return Err(invalid(
                "[package] display_name must be 1 to 40 characters on one line, without surrounding spaces",
            ));
        }
        self.check_limits().map_err(invalid)?;
        self.check_chains().map_err(invalid)?;
        self.check_tags().map_err(invalid)?;
        for path in self.assets() {
            check_path(path).map_err(invalid)?;
            if [MANIFEST, COMPONENT, DESCRIPTOR, PROVENANCE].contains(&path) {
                return Err(invalid(format!(
                    "an icon, skill, guards or onchain file cannot be {path}"
                )));
            }
        }
        let declared = self.members();
        for (i, skill) in self.skills.iter().enumerate() {
            if skill.id.is_empty() || self.skills[..i].iter().any(|s| s.id == skill.id) {
                return Err(invalid(format!(
                    "skill id {:?} is empty or repeated",
                    skill.id
                )));
            }
            if !skill.path.ends_with(".md") {
                return Err(invalid(format!("skill {} is not a .md file", skill.id)));
            }
        }
        if let Some(path) = members
            .keys()
            .find(|p| *p != COMPONENT && !declared.contains(*p))
        {
            return Err(ReleaseRejection::new(
                RejectionCode::BundleInvalid,
                format!("member {path} is not declared in {MANIFEST}"),
            ));
        }
        let optional = self.optional();
        if let Some(path) =
            (declared.difference(&optional)).find(|path| !members.contains_key(*path))
        {
            return Err(invalid(format!("{path} is not in the bundle")));
        }
        let library = match self.grammar() {
            Grammar::V1_0 => Icon::Library,
            Grammar::V1_1 => Icon::Mark,
        };
        let package = self.icon.as_deref().map(|icon| (icon, library));
        for (icon, role) in package.into_iter().chain(self.icons()) {
            check_icon(icon, &members[icon], role)
                .map_err(|e| invalid(format!("icon {icon}: {e}")))?;
        }
        for skill in &self.skills {
            std::str::from_utf8(&members[&skill.path])
                .map_err(|_| invalid(format!("skill {} is not UTF-8 text", skill.path)))?;
        }
        if let Some(path) = &self.guards {
            crate::guards::PackageGuards::parse(&members[path], catalogue)
                .map_err(|e| invalid(format!("{path}: {e:#}")))?;
        }
        let descriptor = self.descriptor(members)?;
        if let Some(descriptor) = &descriptor
            && !descriptor.written(&members[DESCRIPTOR], members)
        {
            return Err(ReleaseRejection::new(
                RejectionCode::BundleInvalid,
                format!("{DESCRIPTOR} is not what {MANIFEST} compiles to; pack it again"),
            ));
        }
        Ok(descriptor)
    }

    /// `chains` are known words, none twice, and cover the transaction
    /// families and every typed-data domain's chain. A package without
    /// `chains` is chain-neutral: no transactions, no domain with a chain id.
    fn check_chains(&self) -> Result<(), String> {
        let capabilities = &self.config.capabilities;
        let mut domains = capabilities
            .signatures
            .iter()
            .filter(|signature| signature.kind == SignatureKind::EvmTypedData)
            .flat_map(|signature| &signature.domains)
            .filter_map(|domain| domain.chain_id);
        let Some(chains) = &self.chains else {
            if let Some(family) = capabilities.transactions.first() {
                return Err(format!(
                    "[capabilities] transactions on {} needs [package] chains",
                    word(*family)
                ));
            }
            return match domains.next() {
                Some(id) => Err(format!(
                    "a signature domain on chain {id} needs [package] chains"
                )),
                None => Ok(()),
            };
        };
        if chains.is_empty() {
            return Err("[package] chains is empty; omit it for a chain-neutral package".into());
        }
        if let Some(missing) = capabilities
            .transactions
            .iter()
            .find(|wanted| !chains.iter().any(|chain| family(chain) == Some(**wanted)))
        {
            let family = word(*missing);
            return Err(format!(
                "[capabilities] transactions on {family} need an {family} chain in [package] chains"
            ));
        }
        let covered = |id: u64| {
            chains.iter().any(|chain| {
                wildcard_family(chain) == Some(aomi_sandbox::Family::Evm)
                    || CHAINS
                        .iter()
                        .any(|(name, _, chain_id)| name == chain && *chain_id == Some(id))
            })
        };
        match domains.find(|id| !covered(*id)) {
            Some(id) => Err(format!(
                "a signature domain is on chain {id}, which [package] chains does not name"
            )),
            None => Ok(()),
        }
    }

    /// `tags` are words from [`TAGS`], none twice.
    fn check_tags(&self) -> Result<(), String> {
        for (i, tag) in self.tags.iter().enumerate() {
            if !TAGS.contains(&tag.as_str()) {
                return Err(format!(
                    "[package] tag {tag:?} is not one of {}",
                    TAGS.join(", ")
                ));
            }
            if self.tags[..i].contains(tag) {
                return Err(format!("[package] tag {tag} is listed twice"));
            }
        }
        Ok(())
    }

    /// `[limits]` within the §9 maxima.
    fn check_limits(&self) -> Result<(), String> {
        let limits = &self.config.limits;
        let over = [
            ("timeout_s", limits.timeout_s, Limits::MAX_TIMEOUT.as_secs()),
            (
                "memory_mib",
                limits.memory_mib,
                (Limits::MAX_MEMORY / (1024 * 1024)) as u64,
            ),
            (
                "http_requests",
                limits.http_requests.map(u64::from),
                u64::from(Limits::MAX_HTTP_REQUESTS),
            ),
            (
                "chain_reads",
                limits.chain_reads.map(u64::from),
                u64::from(Limits::MAX_CHAIN_READS),
            ),
        ];
        match over
            .into_iter()
            .find(|(_, value, max)| value.is_some_and(|v| v > *max))
        {
            Some((key, _, max)) => Err(format!("[limits] {key} is above {max}")),
            None => Ok(()),
        }
    }
}

fn invalid(message: impl Into<String>) -> ReleaseRejection {
    ReleaseRejection::new(RejectionCode::ManifestInvalid, message)
}

/// Merges the `[onchain]` sections of `[package] onchain` file `path`
/// into `value`: a `.toml` file of only `[onchain.<label>]` tables, no
/// label also in `aomi.toml`.
fn include(
    value: &mut toml::Value,
    path: &str,
    file: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<(), ReleaseRejection> {
    check_path(path).map_err(invalid)?;
    if !path.ends_with(".toml") || path == MANIFEST {
        return Err(invalid(format!(
            "[package] onchain {path:?} is a .toml file other than {MANIFEST}"
        )));
    }
    let bytes = file(path).ok_or_else(|| invalid(format!("{path} is not in the bundle")))?;
    let text = std::str::from_utf8(&bytes).map_err(|_| invalid(format!("{path} is not UTF-8")))?;
    let mut table: toml::Table =
        toml::from_str(text).map_err(|e| invalid(format!("{path}: {e}")))?;
    if let Some(key) = table.keys().find(|k| *k != "onchain") {
        return Err(invalid(format!(
            "{path}: {key} is not [onchain.<label>]; only [onchain] sections go in it"
        )));
    }
    let Some(toml::Value::Table(sections)) = table.remove("onchain") else {
        return Err(invalid(format!("{path}: no [onchain.<label>] sections")));
    };
    let root = (value.as_table_mut())
        .ok_or_else(|| invalid(format!("{MANIFEST}: not a table")))?
        .entry("onchain")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let root = (root.as_table_mut()).ok_or_else(|| invalid("onchain is not a table"))?;
    for (label, section) in sections {
        if root.contains_key(&label) {
            return Err(invalid(format!(
                "[onchain.{label}] is in both {MANIFEST} and {path}"
            )));
        }
        root.insert(label, section);
    }
    Ok(())
}

/// A release row's stored manifest ([`PackageManifest::json`]) as the
/// Library, Build and agent publishing read it. It never validates: a key
/// that is missing or not of its type reads as empty and an entry that does
/// not read is left out, so a release stored under older rules still shows.
#[derive(Clone, Copy, Debug)]
pub struct StoredManifest<'a>(pub &'a Value);

/// A `[package] skills` entry as a card shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSkill {
    pub id: String,
    #[serde(default)]
    pub description: String,
}

/// A `[[secrets]]` slot as a card shows it; never a value.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct StoredSlot {
    pub name: String,
    pub owner: SecretOwner,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub required: bool,
}

impl StoredManifest<'_> {
    pub fn description(&self) -> String {
        let description = self.0["package"]["description"].as_str();
        description.unwrap_or_default().to_owned()
    }

    /// `[package] chains`, which publish fills from `[onchain]`; `None` for
    /// a chain-neutral package.
    pub fn chains(&self) -> Option<Vec<String>> {
        let chains = &self.0["package"]["chains"];
        chains.is_array().then(|| {
            (entries::<String>(chains).iter())
                .map(|chain| canonical_chain(chain).to_owned())
                .collect()
        })
    }

    /// `[package] tags` as a card shows them: the entries that read.
    pub fn tags(&self) -> Vec<String> {
        entries(&self.0["package"]["tags"])
    }

    /// `[package] tags` as an agent's `tag:` selectors match them: the whole
    /// list, or none when any entry does not read, so a malformed list never
    /// adds a package to a selection or takes one out.
    pub fn selector_tags(&self) -> Vec<String> {
        Vec::deserialize(&self.0["package"]["tags"]).unwrap_or_default()
    }

    pub fn skills(&self) -> Vec<StoredSkill> {
        entries(&self.0["package"]["skills"])
    }

    pub fn secrets(&self) -> Vec<StoredSlot> {
        entries(&self.0["secrets"])
    }

    pub fn limits(&self) -> Map<String, Value> {
        self.0["limits"].as_object().cloned().unwrap_or_default()
    }

    /// `[tools.<short>]` title, icon, group and `writes = true`, each that
    /// reads.
    pub fn tool_display(&self, short: &str) -> ToolDisplay {
        let tool = &self.0["tools"][short];
        let text = |key: &str| tool[key].as_str().map(str::to_owned);
        ToolDisplay {
            title: text("title"),
            icon: text("icon"),
            group: text("group"),
            writes: tool["writes"] == true,
        }
    }

    /// Whether tool `short` (its short name) writes: its `[tools.<short>]
    /// writes`; unclassified, whether the package reaches any network host,
    /// so an unclassified network tool counts (fail closed).
    pub fn writes(&self, short: &str) -> bool {
        match &self.0["tools"][short]["writes"] {
            Value::Bool(writes) => *writes,
            _ => (self.0["network"]["hosts"].as_array()).is_some_and(|hosts| !hosts.is_empty()),
        }
    }
}

/// The entries of `list` that read as `T`.
fn entries<T: DeserializeOwned>(list: &Value) -> Vec<T> {
    let list = list.as_array().into_iter().flatten();
    list.filter_map(|entry| T::deserialize(entry).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(fields: &str) -> Result<PackageManifest, ReleaseRejection> {
        PackageManifest::parse(&format!(
            "[package]\nname = \"example\"\ndescription = \"Example\"\nversion = \"1.0.0\"\nengine = \"^1.0\"\n{fields}"
        ))
    }

    #[test]
    fn chains_cover_transactions_and_typed_data_domains() {
        for (chain, permission, covered) in [
            ("base", "evm", true),
            ("evm:*", "evm", true),
            ("solana", "svm", true),
            ("svm:*", "svm", true),
            ("evm:*", "svm", false),
            ("svm:*", "evm", false),
        ] {
            let package = manifest(&format!(
                "chains = [{chain:?}]\n[capabilities]\ntransactions = [{permission:?}]"
            ))
            .unwrap();
            assert_eq!(
                package.check_chains().is_ok(),
                covered,
                "{chain}, {permission}"
            );
        }
        for (chain, covered) in [
            ("base", true),
            ("ethereum", false),
            ("evm:*", true),
            ("svm:*", false),
        ] {
            let package = manifest(&format!("chains = [{chain:?}]\n[[capabilities.signatures]]\nkind = \"evm-typed-data\"\ndomains = [{{ chain_id = 8453 }}]")).unwrap();
            assert_eq!(package.check_chains().is_ok(), covered, "{chain}");
        }
        for bad in ["*", "base:*", "solana:*", "1", "unknown"] {
            assert!(manifest(&format!("chains = [{bad:?}]")).is_err());
        }
        assert!(manifest("chains = [\"svm\", \"svm:*\"]").is_err());
    }

    #[test]
    fn deployment_keys_are_names_even_under_a_wildcard() {
        for (name, f, address) in [
            ("base", "evm", "0x0000000000000000000000000000000000000001"),
            (
                "solana",
                "svm",
                "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD",
            ),
        ] {
            let wildcard = format!("{f}:*");
            for selector in [name, &wildcard] {
                let package = |key| {
                    manifest(&format!("chains = [{selector:?}]\n[onchain.pool]\naddress = {{ {key:?} = {address:?} }}")).unwrap()
                };
                assert!(package(name).descriptor(&BTreeMap::new()).is_ok());
                assert!(package(&wildcard).descriptor(&BTreeMap::new()).is_err());
                assert!(package(f).descriptor(&BTreeMap::new()).is_err());
            }
        }
    }

    #[test]
    fn stored_and_written_chain_words_have_one_spelling() {
        let written = manifest("chains = [\"evm\", \"svm\", \"base\"]").unwrap();
        assert_eq!(
            written.json["package"]["chains"],
            json!(["evm:*", "svm:*", "base"])
        );
        let mut old = written.json.clone();
        old["package"]["chains"] = json!(["evm", "svm", "base"]);
        assert_eq!(
            PackageManifest::stored(&old).unwrap().chains,
            written.chains
        );
        assert_eq!(StoredManifest(&old).chains(), written.chains);
        assert!(manifest("").unwrap().chains.is_none());
        let inferred = manifest(
            "[onchain.pool]\naddress = { base = \"0x0000000000000000000000000000000000000001\" }",
        )
        .unwrap();
        assert_eq!(inferred.json["package"]["chains"], json!(["base"]));
    }
}
