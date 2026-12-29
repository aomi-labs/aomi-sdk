//! A package folder's whole `aomi.yaml` (CONTRACT.md §8, Part C of the
//! design). [`crate::aomi_yaml`] reads the file into the sections below; the
//! host-enforced part is the sandbox's [`PackageConfig`]; this adds the
//! Library card, skills and guards, and checks the file against the bundle
//! it ships in.

use std::collections::{BTreeMap, BTreeSet};

use aomi_sandbox::{Limits, PackageConfig, SecretOwner, SignatureKind};
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::contracts::{Contract, DESCRIPTOR, Descriptor};
use crate::guards::Catalogue;
use crate::icon::check_icon;
use crate::provenance::PROVENANCE;
use crate::version::{parse_engine, parse_version};
use crate::vocabulary::{
    CHAINS, TAGS, canonical_chain, chains_schema, family, read_chains, wildcard_family, word,
};
use crate::{RejectionCode, ReleaseRejection, check_path, is_name};

pub(crate) const MANIFEST: &str = crate::aomi_yaml::AOMI_YAML;
/// The 1.x manifest, refused with the converter's name.
pub(crate) const OLD_MANIFEST: &str = "aomi.toml";
/// What a folder or bundle with only an `aomi.toml` is told.
pub(crate) const MIGRATE: &str = "aomi.toml is the 1.x manifest; convert the project or package with `aomi-build-core migrate <dir>` (aomi build migrate)";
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
    /// `[contracts.<label>]` sections, by label (D2).
    pub contracts: BTreeMap<String, Contract>,
    /// What only `aomi.yaml` says: tokens, watched events, claim rules.
    pub extras: crate::aomi_yaml::Extras,
    /// The file as written, as JSON, with the default `chains`: the release
    /// row's manifest.
    pub json: Value,
}

/// Instructions the model loads when they fit the request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Skill {
    /// The skill's name in this package, each once. Not empty.
    pub id: String,
    /// Path of its `.md` file, relative to the package folder.
    pub path: String,
    /// When to load it, for the model: what a person would be asking for.
    pub description: String,
}

/// The keys the sandbox does not read.
#[derive(Deserialize, JsonSchema)]
struct Card {
    package: CardInfo,
    #[serde(default)]
    contracts: BTreeMap<String, Contract>,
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
    /// chains of its `[contracts]` addresses, or none for a chain-neutral package.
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
}

pub struct PackageHead {
    pub name: String,
    /// Generates a contract descriptor: has contracts or defines (not only references) tokens.
    pub contracts: bool,
}

impl PackageManifest {
    /// The JSON Schema for editors of a package `aomi.yaml` or a project root
    /// `aomi.yaml`, from the Rust types.
    pub fn schema() -> Value {
        let mut generator = SchemaSettings::draft07().into_generator();
        let root = generator.subschema_for::<crate::RootManifest>();
        let package = generator.subschema_for::<crate::aomi_yaml::AomiYaml>();
        json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "title": "aomi.yaml: a project root (project:) or a package (package:)",
            "oneOf": [root, package],
            "definitions": generator.take_definitions(true),
        })
    }

    /// A package `aomi.yaml` read alone, before packing it checks the rest.
    pub fn head(text: &str) -> Result<PackageHead, ReleaseRejection> {
        use aomi_sandbox::yaml::Node;

        let node =
            aomi_sandbox::yaml::load(text).map_err(|e| invalid(format!("{MANIFEST}: {e}")))?;
        let Some(Node::Str(name)) = node.get("package").and_then(|p| p.get("name")) else {
            return Err(invalid(format!("{MANIFEST}: package.name is required")));
        };
        let contracts = matches!(node.get("contracts"), Some(Node::Map(rows)) if !rows.is_empty())
            || matches!(node.get("tokens"), Some(Node::Map(rows))
                if rows.iter().any(|(_, token)| matches!(token, Node::Map(_))));
        let name = name.clone();
        Ok(PackageHead { name, contracts })
    }

    /// Parses `aomi.yaml`.
    pub fn parse(text: &str) -> Result<Self, ReleaseRejection> {
        let (value, extras) =
            crate::aomi_yaml::read(text).map_err(|e| invalid(format!("{MANIFEST}: {e}")))?;
        let mut manifest = Self::read(toml_of(&value).expect("a map"))?;
        // The release row keeps what only aomi.yaml says beside the rest.
        if !extras.tokens.is_empty() {
            manifest.json["tokens"] = json!(extras.tokens);
        }
        if !extras.watch.is_empty() {
            let watch: Map<String, Value> = (extras.watch.iter())
                .map(|(label, events)| {
                    let events: Map<String, Value> = (events.iter())
                        .map(|(event, w)| {
                            let at = match (&w.position, &w.holder, &w.range) {
                                (Some(a), _, _) => json!({ "position": a }),
                                (_, Some(a), _) => json!({ "holder": a }),
                                (_, _, Some(r)) => json!({ "range": r }),
                                _ => Value::Null,
                            };
                            (event.clone(), at)
                        })
                        .collect();
                    (label.clone(), Value::Object(events))
                })
                .collect();
            manifest.json["portfolio"] = json!({ "watch": watch });
        }
        if !extras.parts.is_empty() {
            manifest.json["parts"] = json!(extras.parts);
        }
        if !extras.uses.is_empty() {
            manifest.json["uses"] = json!(extras.uses);
        }
        for (key, value) in &extras.typescript {
            manifest.json[key] = value.clone();
        }
        manifest.extras = extras;
        Ok(manifest)
    }

    /// The manifest a release row stores (its [`PackageManifest::json`]).
    /// Its tokens and watched events come back as [`Self::extras`] and
    /// stay in [`Self::json`].
    pub fn stored(json: &Value) -> Result<Self, ReleaseRejection> {
        let mut rest = json.clone();
        let parts = rest.as_object_mut().and_then(|m| m.remove("parts"));
        let uses = rest.as_object_mut().and_then(|m| m.remove("uses"));
        let typescript: Map<String, Value> = ["modules", "imports"]
            .into_iter()
            .filter_map(|key| rest.as_object_mut()?.remove_entry(key))
            .collect();
        let (tokens, portfolio) = match rest.as_object_mut() {
            Some(map) => (map.remove("tokens"), map.remove("portfolio")),
            None => (None, None),
        };
        let value = toml_of(&rest).ok_or_else(|| invalid(format!("{MANIFEST}: not a table")))?;
        let mut manifest = Self::read(value)?;
        let bad = |key: &str, e: serde_json::Error| invalid(format!("{MANIFEST}: {key}: {e}"));
        if let Some(tokens) = tokens {
            manifest.extras.tokens =
                serde_json::from_value(tokens.clone()).map_err(|e| bad("tokens", e))?;
            manifest.json["tokens"] = tokens;
        }
        if let Some(portfolio) = portfolio {
            let watch = portfolio.get("watch").cloned().unwrap_or_default();
            manifest.extras.watch = match watch {
                Value::Null => Default::default(),
                watch => serde_json::from_value(watch).map_err(|e| bad("portfolio", e))?,
            };
            manifest.json["portfolio"] = portfolio;
        }
        if let Some(parts) = parts {
            manifest.extras.parts =
                serde_json::from_value(parts.clone()).map_err(|e| bad("parts", e))?;
            manifest.json["parts"] = parts;
        }
        if let Some(uses) = uses {
            manifest.extras.uses =
                serde_json::from_value(uses.clone()).map_err(|e| bad("uses", e))?;
            manifest.json["uses"] = uses;
        }
        for (key, value) in &typescript {
            manifest.json[key] = value.clone();
        }
        manifest.extras.typescript = typescript;
        Ok(manifest)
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
                    "[package] engine is required: write engine = \"^2.0\"",
                ));
            }
        };
        let engine = parse_engine(&engine_text)?;
        let Card { package, contracts } = card.try_into().map_err(invalid)?;
        if let Some(label) = contracts.keys().find(|l| !is_name(l) || *l == "wallet") {
            return Err(self::invalid(format!(
                "[contracts.{label}] the label must be [a-z0-9-] and not wallet"
            )));
        }
        if contracts.contains_key("nonzero") {
            return Err(self::invalid("[contracts.nonzero] nonzero is reserved"));
        }
        let mut json = serde_json::to_value(&value).map_err(|e| self::invalid(e.to_string()))?;
        // D19: without `chains`, a package's chains are its `[contracts]`
        // address keys, in the release row's manifest too.
        let chains = package.chains.or_else(|| {
            let keys: BTreeSet<&String> =
                contracts.values().flat_map(|c| c.address.keys()).collect();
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
            contracts,
            extras: Default::default(),
            json,
        })
    }

    /// The bundle members the file declares, itself included: its assets,
    /// the generated `provenance.json` and, with `[contracts]`, each interface
    /// file and the compiled `descriptor.json`. The component is optional: a
    /// package without one has no tools.
    pub fn members(&self) -> BTreeSet<String> {
        let mut members = BTreeSet::from([MANIFEST.to_owned(), PROVENANCE.to_owned()]);
        members.extend(self.assets().map(str::to_owned));
        if !self.contracts.is_empty() {
            members.insert(DESCRIPTOR.to_owned());
            members.extend(
                self.contracts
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
        let mut optional: BTreeSet<String> = (self.contracts.iter())
            .filter(|(_, contract)| contract.address_only())
            .filter_map(|(label, contract)| contract.interface(label))
            .collect();
        optional.insert(PROVENANCE.to_owned());
        for path in self.assets() {
            optional.remove(path);
        }
        optional
    }

    /// The `[contracts]` sections resolved against their interfaces in
    /// `members`; `None` without any.
    pub(crate) fn descriptor(
        &self,
        members: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Option<Descriptor>, ReleaseRejection> {
        // Token addresses and feeds first, so their errors name the token.
        self.check_token_addresses().map_err(invalid)?;
        if self.contracts.is_empty() {
            return Ok(None);
        }
        let chains = self.chains.as_deref().unwrap_or_default();
        Descriptor::compile(&self.contracts, chains, members)
            .map(Some)
            .map_err(invalid)
    }

    /// The canonical `descriptor.json` the file compiles to, its interface
    /// files read from `folder`; `None` without contracts.
    pub fn compile_descriptor(
        &self,
        folder: &std::path::Path,
    ) -> Result<Option<Vec<u8>>, ReleaseRejection> {
        let mut members = BTreeMap::new();
        for path in self.members() {
            check_path(&path).map_err(invalid)?;
            let file = folder.join(&path);
            if file.exists() {
                let bytes = crate::bundle::read_member(&file, &path)?;
                members.insert(path, bytes);
            }
        }
        Ok(self.descriptor(&members)?.map(|d| d.bytes(&members)))
    }

    /// The icon, skill, guards, contract and token icon paths, and the
    /// TypeScript files of a release that has them.
    fn assets(&self) -> impl Iterator<Item = &str> {
        let mut paths: Vec<&str> = (self.icon.as_deref().into_iter())
            .chain(self.skills.iter().map(|skill| skill.path.as_str()))
            .chain(self.guards.as_deref())
            .chain(
                (self
                    .extras
                    .typescript
                    .get("modules")
                    .and_then(Value::as_object))
                .into_iter()
                .flat_map(|modules| modules.values().filter_map(Value::as_str)),
            )
            .chain(self.contracts.values().filter_map(|c| c.icon.as_deref()))
            .chain(self.contracts.values().filter_map(|c| match &c.token {
                Some(crate::contracts::TokenEntry::Own(t)) => t.icon.as_deref(),
                _ => None,
            }))
            .collect();
        paths.sort_unstable();
        paths.dedup();
        paths.into_iter()
    }

    /// What a release packed or published now must say: `engine`, not an
    /// old key, and a `version`, and no TypeScript. Only stored releases read
    /// otherwise.
    pub(crate) fn new_release(&self) -> Result<(), ReleaseRejection> {
        if !self.extras.typescript.is_empty() {
            return Err(invalid(
                "remove `modules` and `imports`; TypeScript belongs in a workflow, not in a package",
            ));
        }
        match self.old_engine_key {
            Some("contract") => {
                return Err(invalid(
                    "[package] contract is the name before SDK 8; write engine = \"^2.0\" and a version",
                ));
            }
            Some(key) => {
                return Err(invalid(format!(
                    "[package] {key} is the name before SDK 8 versioning; write engine = \"^2.0\" and a version"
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
                    "an icon, skill or guards file cannot be {path}"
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
        if let Some(icon) = &self.icon {
            check_icon(icon, &members[icon]).map_err(|e| invalid(format!("icon {icon}: {e}")))?;
        }
        // Contract and token icons are SVGs held to the package icon's rules.
        for (label, contract) in &self.contracts {
            let token = match &contract.token {
                Some(crate::contracts::TokenEntry::Own(t)) => t.icon.as_deref(),
                _ => None,
            };
            for (key, icon) in [("contracts", contract.icon.as_deref()), ("tokens", token)] {
                let Some(icon) = icon.filter(|i| Some(*i) != self.icon.as_deref()) else {
                    continue;
                };
                check_icon(icon, &members[icon])
                    .map_err(|e| invalid(format!("{key}.{label}.icon {icon}: {e}")))?;
            }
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
        self.check_watch(members).map_err(invalid)?;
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

    /// Token addresses and oracle feeds through the one address-map check
    /// (known chains the package covers, valid addresses).
    fn check_token_addresses(&self) -> Result<(), String> {
        let chains = self.chains.as_deref().unwrap_or_default();
        for (label, token) in &self.extras.tokens {
            let map = |v: &Value| -> Vec<(String, String)> {
                (v.as_object().into_iter().flatten())
                    .map(|(c, a)| (c.clone(), a.as_str().unwrap_or_default().to_owned()))
                    .collect()
            };
            if let Some(address) = token.get("address") {
                // A native coin's chains are checked where its entry compiles.
                let mut entries = map(address);
                let written = entries.len();
                entries.retain(|(_, a)| a != crate::contracts::NATIVE);
                if written > 0 && entries.is_empty() {
                    continue;
                }
                crate::contracts::address_map(
                    &format!("tokens.{label}.address"),
                    entries.iter().map(|(c, a)| (c, a)),
                    chains,
                )?;
            }
            if let Some(oracle) = token
                .get("price")
                .and_then(|p| p.get("oracle"))
                .filter(|o| !o.is_null())
            {
                let entries = map(oracle);
                crate::contracts::address_map(
                    &format!("tokens.{label}.price.oracle"),
                    entries.iter().map(|(c, a)| (c, a)),
                    chains,
                )?;
            }
        }
        Ok(())
    }

    /// `portfolio.watch`: each event and argument is in the contract's ABI.
    fn check_watch(&self, members: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
        for (label, events) in &self.extras.watch {
            let contract = &self.contracts[label];
            let path = contract.interface(label).unwrap_or_default();
            let abi: alloy_json_abi::JsonAbi = (members.get(&path))
                .and_then(|bytes| serde_json::from_slice(bytes).ok())
                .ok_or_else(|| format!("portfolio.watch.{label}: {path} is not in the bundle"))?;
            for (event, watch) in events {
                let found = (abi.events.get(event))
                    .and_then(|overloads| overloads.first())
                    .ok_or_else(|| format!("portfolio.watch.{label}.{event}: no such event"))?;
                let args: Vec<&String> = (watch.position.iter())
                    .chain(&watch.holder)
                    .chain(watch.range.iter().flatten())
                    .collect();
                for arg in args {
                    if !found.inputs.iter().any(|i| &i.name == arg) {
                        return Err(format!(
                            "portfolio.watch.{label}.{event}: no argument {arg}"
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// The host dispatches by export name across all parts. Check claims
    /// against the same set of local and imported exports it will load.
    pub(crate) fn check_readers(
        &self,
        readers: &[(String, Option<String>)],
    ) -> Result<(), ReleaseRejection> {
        let local = readers
            .iter()
            .map(|(name, part)| (name.clone(), part.as_deref()));
        let imported = self
            .extras
            .uses
            .keys()
            .map(|label| (label.replace('-', "_"), self.reader_part(label)));
        let mut exports = BTreeMap::new();
        for (name, part) in local.chain(imported) {
            if let Some(part) = part
                && !self.extras.parts.contains_key(part)
            {
                return Err(invalid(format!(
                    "reader {name} reads part {part}, which {MANIFEST} does not declare; a reader of the whole package has PART = None"
                )));
            }
            if exports.insert(name.clone(), part).is_some() {
                return Err(invalid(format!("duplicate reader name {name}")));
            }
        }
        let readers = exports.iter().map(|(name, part)| (name.as_str(), *part));
        for (label, contract) in &self.contracts {
            if contract.claim.is_some()
                && crate::reader_index(label, self.reader_part(label), readers.clone()).is_none()
            {
                return Err(invalid(format!(
                    "contracts.{label}: claimed but no Portfolio reader reads it"
                )));
            }
        }
        Ok(())
    }

    /// The scope a claim belongs to, independent of the order of exported readers.
    pub fn reader_part(&self, label: &str) -> Option<&str> {
        self.extras
            .parts
            .iter()
            .find(|(_, labels)| labels.iter().any(|l| l == label))
            .map(|(name, _)| name.as_str())
    }

    /// The deployments of the tokens this package defines, resolved once:
    /// (label, chain, address normalized by family, address as written).
    /// A definition without `address` has its contract's, so this is what
    /// the descriptor stores. EVM addresses are lowercased; a Solana mint
    /// keeps its case, which is significant.
    pub fn token_deployments(&self) -> Vec<(&str, &str, String, &str)> {
        let mut out = Vec::new();
        for (label, contract) in &self.contracts {
            let Some(crate::contracts::TokenEntry::Own(_)) = &contract.token else {
                continue;
            };
            for (chain, address) in &contract.address {
                let normal = match family(chain) {
                    Some(aomi_sandbox::Family::Evm) => address.to_ascii_lowercase(),
                    _ => address.clone(),
                };
                out.push((label.as_str(), chain.as_str(), normal, address.as_str()));
            }
        }
        out
    }

    /// C5: a token this package defines at an address a listed token has
    /// (`listed`: (chain, address normalized as [`Self::token_deployments`]
    /// does) → its reference, such as `aomi/tokens:usdc`) must refer to it
    /// instead. The token list comes from the registry's release, so the
    /// host runs this at publish; a local build runs it when given a list.
    pub fn check_tokens(
        &self,
        listed: &BTreeMap<(String, String), String>,
    ) -> Result<(), ReleaseRejection> {
        for (label, chain, normal, written) in self.token_deployments() {
            if let Some(reference) = listed.get(&(chain.to_owned(), normal)) {
                return Err(invalid(format!(
                    "tokens.{label}: {chain} {written:?} is {reference}; refer to it"
                )));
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

/// What an `aomi.yaml` is: a project root (`project:`) or a package
/// (`package:`). A file with both, or neither, is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Project,
    Package,
}

/// The kind of a parsed `aomi.yaml`.
pub fn kind(node: &aomi_sandbox::yaml::Node) -> Result<Kind, String> {
    match (node.get("project").is_some(), node.get("package").is_some()) {
        (true, false) => Ok(Kind::Project),
        (false, true) => Ok(Kind::Package),
        (true, true) => {
            Err("a file has project: (a project root) or package: (a package), not both".into())
        }
        (false, false) => {
            Err("project: (a project root) or package: (a package) is required".into())
        }
    }
}

/// The kind of an `aomi.yaml` text.
pub fn kind_of(text: &str) -> Result<Kind, String> {
    kind(&aomi_sandbox::yaml::load(text)?)
}

/// JSON as TOML: a stored manifest, or what `aomi.yaml` compiles to.
pub(crate) fn toml_of(json: &Value) -> Option<toml::Value> {
    Some(match json {
        Value::Null => return None,
        Value::Bool(b) => toml::Value::Boolean(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => toml::Value::Integer(i),
            None => toml::Value::Float(n.as_f64()?),
        },
        Value::String(s) => toml::Value::String(s.clone()),
        Value::Array(items) => toml::Value::Array(items.iter().filter_map(toml_of).collect()),
        Value::Object(map) => toml::Value::Table(
            map.iter()
                .filter_map(|(k, v)| Some((k.clone(), toml_of(v)?)))
                .collect(),
        ),
    })
}

fn invalid(message: impl Into<String>) -> ReleaseRejection {
    ReleaseRejection::new(RejectionCode::ManifestInvalid, message)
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

    /// `[package] chains`, which publish fills from `[contracts]`; `None` for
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

    /// `tools.<short>.icon`: the path of its rows' icon in the bundle.
    pub fn tool_icon(&self, short: &str) -> Option<String> {
        self.0["tools"][short]["icon"].as_str().map(str::to_owned)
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

    /// An `aomi.yaml` with `package` lines added, then the other sections.
    fn manifest(package: &str, rest: &str) -> Result<PackageManifest, ReleaseRejection> {
        PackageManifest::parse(&format!(
            "package:\n  name: example\n  display_name: Example\n  description: Example\n  version: 1.0.0\n  engine: ^2.0\n{package}{rest}"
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
            let package = manifest(
                &format!("  chains: [{chain:?}]\n"),
                &format!("permissions:\n  transactions: [{permission}]\n"),
            )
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
            let package = manifest(
                &format!("  chains: [{chain:?}]\n"),
                "permissions:\n  signatures:\n    - { kind: evm-typed-data, domains: [{ chain_id: 8453 }] }\n",
            )
            .unwrap();
            assert_eq!(package.check_chains().is_ok(), covered, "{chain}");
        }
        for bad in ["*", "base:*", "solana:*", "1", "unknown"] {
            assert!(manifest(&format!("  chains: [{bad:?}]\n"), "").is_err());
        }
        assert!(manifest("  chains: [svm, \"svm:*\"]\n", "").is_err());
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
                let package = |key: &str| {
                    manifest(
                        &format!("  chains: [{selector:?}]\n"),
                        &format!(
                            "contracts:\n  pool:\n    addresses: {{ {key:?}: {address:?} }}\n"
                        ),
                    )
                    .unwrap()
                };
                assert!(package(name).descriptor(&BTreeMap::new()).is_ok());
                assert!(package(&wildcard).descriptor(&BTreeMap::new()).is_err());
                assert!(package(f).descriptor(&BTreeMap::new()).is_err());
            }
        }
    }

    #[test]
    fn stored_and_written_chain_words_have_one_spelling() {
        let written = manifest("  chains: [evm, svm, base]\n", "").unwrap();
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
        assert!(manifest("", "").unwrap().chains.is_none());
        let inferred = manifest(
            "",
            "contracts:\n  pool:\n    addresses: { base: \"0x0000000000000000000000000000000000000001\" }\n",
        )
        .unwrap();
        assert_eq!(inferred.json["package"]["chains"], json!(["base"]));
    }

    /// A13: a stored release reloads with its tokens and watched events.
    #[test]
    fn a_stored_release_keeps_its_tokens_and_watches() {
        let m = manifest(
            "  chains: [base]\n",
            "contracts:\n  positions: { addresses: { base: \"0x0000000000000000000000000000000000000001\" } }\ntokens:\n  usdc: aomi/tokens:usdc\n  mine: { address: { base: \"0x0000000000000000000000000000000000000002\" }, symbol: MINE, name: Mine, decimals: 18, price: market }\nportfolio:\n  watch:\n    positions:\n      Collect: { position: tokenId }\n      Transfer: { holder: to }\n",
        )
        .unwrap();
        let again = PackageManifest::stored(&m.json).unwrap();
        assert_eq!(again.json, m.json);
        assert_eq!(again.extras.tokens, m.extras.tokens);
        assert_eq!(again.extras.tokens.len(), 2);
        assert_eq!(
            format!("{:?}", again.extras.watch),
            format!("{:?}", m.extras.watch)
        );
        assert_eq!(again.extras.watch["positions"].len(), 2);
        assert_eq!(again.contracts, m.contracts);
    }

    /// A11: readers are held to their part and each claim to a reader of
    /// its scope, not counted.
    #[test]
    fn every_claim_has_a_reader_of_its_scope() {
        let m = manifest(
            "  chains: [base]\n",
            "contracts:\n  factory: { addresses: { base: \"0x0000000000000000000000000000000000000001\" } }\n  pair:\n    claim: { parent: factory }\n",
        )
        .unwrap();
        let reader = |part: Option<&str>| vec![("pairs".to_owned(), part.map(str::to_owned))];
        assert!(m.check_readers(&reader(None)).is_ok());
        let e = m.check_readers(&reader(Some("v9"))).unwrap_err().message;
        assert!(e.contains("reader pairs reads part v9"), "{e}");
        let e = m.check_readers(&[]).unwrap_err().message;
        assert_eq!(
            e,
            "contracts.pair: claimed but no Portfolio reader reads it"
        );
        // A package without claims may still ship a whole-package reader.
        let plain = manifest("", "").unwrap();
        assert!(plain.check_readers(&reader(None)).is_ok());
        assert!(plain.check_readers(&[]).is_ok());
    }

    #[test]
    fn named_readers_and_standard_references_round_trip() {
        let m = manifest(
            "  chains: [base]\n",
            r#"parts:
  v3:
    name: Lending V3
    contracts:
      loans: { claim: { api: rust } }
contracts:
  vault:
    claim: { api: rust }
    uses: aomi/erc4626@^1
"#,
        )
        .unwrap();
        let stored = PackageManifest::stored(&m.json).unwrap();
        assert_eq!(stored.json, m.json);
        assert_eq!(stored.reader_part("loans"), Some("v3"));
        assert_eq!(stored.extras.uses["vault"], "aomi/erc4626@^1");
        assert!(
            stored
                .check_readers(&[("read".into(), Some("v3".into()))])
                .is_ok()
        );
        assert!(stored.check_readers(&[("read".into(), None)]).is_err());
        // The global export table cannot hold a duplicate even in another part.
        let local = ("vault".to_owned(), Some("v3".to_owned()));
        let error = stored.check_readers(&[local]).unwrap_err();
        assert!(error.message.contains("duplicate reader name vault"));
    }

    #[test]
    fn imported_aliases_count_when_binding_local_claims() {
        let m = manifest(
            "  chains: [base]\n",
            r#"contracts:
  pool: { claim: { api: rust } }
  v3-vault:
    claim: { api: rust }
    uses: aomi/erc4626@^1
"#,
        )
        .unwrap();
        let local = |name: &str| [(name.to_owned(), None)];
        m.check_readers(&local("pool")).unwrap();
        let error = m.check_readers(&local("positions")).unwrap_err();
        assert!(error.message.contains("contracts.pool"));
        let error = m.check_readers(&local("v3_vault")).unwrap_err();
        assert!(error.message.contains("duplicate reader name v3_vault"));
    }

    #[test]
    fn reader_index_preserves_export_order_and_refuses_ambiguity() {
        let readers = [
            ("other", None),
            ("base", Some("v3")),
            ("v3_pool", Some("v3")),
        ];
        let index = |label, part| crate::reader_index(label, part, readers.into_iter());
        assert_eq!(index("v3-pool", Some("v3")), Some(2));
        assert_eq!(index("pool", Some("v3")), None);
        assert_eq!(index("pool", None), Some(0));
        assert_eq!(index("pool", Some("v2")), None);
    }

    /// C5: what the build refuses once the interface files are in hand.
    mod build_refusals {
        use super::*;

        const ADDR: &str = "\"0x0000000000000000000000000000000000000001\"";

        fn abi(functions: &[(&str, &[&str], &[&str])], events: &[(&str, &[&str])]) -> Vec<u8> {
            let param = |t: &&str| {
                let (ty, name) = t.split_once(' ').unwrap_or((t, ""));
                json!({ "name": name, "type": ty, "internalType": ty })
            };
            let field = |t: &&str| {
                let mut p = param(t);
                p["indexed"] = json!(false);
                p
            };
            let mut items: Vec<Value> = (functions.iter())
                .map(|(name, inputs, outputs)| {
                    json!({
                        "type": "function", "name": name, "stateMutability": "view",
                        "inputs": inputs.iter().map(param).collect::<Vec<_>>(),
                        "outputs": outputs.iter().map(param).collect::<Vec<_>>(),
                    })
                })
                .collect();
            items.extend(events.iter().map(|(name, inputs)| {
                json!({
                    "type": "event", "name": name, "anonymous": false,
                    "inputs": inputs.iter().map(field).collect::<Vec<_>>(),
                })
            }));
            serde_json::to_vec(&items).unwrap()
        }

        fn compiled(rest: &str, files: &[(&str, Vec<u8>)]) -> Result<(), String> {
            let m = manifest("  chains: [base]\n", rest).map_err(|e| e.message)?;
            let members: BTreeMap<String, Vec<u8>> = files
                .iter()
                .map(|(p, b)| (p.to_string(), b.clone()))
                .collect();
            m.descriptor(&members).map_err(|e| e.message)?;
            m.check_watch(&members)
        }

        #[test]
        fn confirm_must_be_a_function_of_the_parent_taking_an_address_and_returning_bool() {
            let factory = abi(&[("isMetaMorpho", &["address"], &["bool"])], &[]);
            let wrong = abi(&[("isMetaMorpho", &["uint256"], &["bool"])], &[]);
            let rest = format!(
                "contracts:\n  factory: {{ abi: abi/factory.json, addresses: {{ base: {ADDR} }} }}\n  vault:\n    claim: {{ parent: factory, confirm: isMetaMorpho }}\n"
            );
            compiled(&rest, &[("abi/factory.json", factory)]).unwrap();
            let e = compiled(&rest, &[("abi/factory.json", wrong)]).unwrap_err();
            assert!(
                e.contains("claim.confirm: isMetaMorpho must take (address) and return bool"),
                "{e}"
            );
            let missing = rest.replace("isMetaMorpho }", "isVault }");
            let e = compiled(&missing, &[("abi/factory.json", abi(&[], &[]))]).unwrap_err();
            assert!(e.contains("claim.confirm: isVault must take"), "{e}");
        }

        /// `same_as` copies rules, not an interface: the contract without the
        /// function is the one named.
        #[test]
        fn same_as_needs_the_functions_in_both_interfaces() {
            let rest = format!(
                "contracts:\n  core: {{ addresses: {{ base: {ADDR} }} }}\n  prime: {{ addresses: {{ base: \"0x0000000000000000000000000000000000000002\" }} }}\ncalls:\n  core: {{ functions: {{ supply: {{ to: $wallet }} }} }}\n  prime: {{ same_as: core }}\n"
            );
            let pool = abi(&[("supply", &["address to"], &[])], &[]);
            let other = abi(&[("deposit", &["address to"], &[])], &[]);
            let files = |prime: &Vec<u8>| {
                [
                    ("abi/core.json", pool.clone()),
                    ("abi/prime.json", prime.clone()),
                ]
            };
            compiled(&rest, &files(&pool)).unwrap();
            let e = compiled(&rest, &files(&other)).unwrap_err();
            assert_eq!(
                e,
                "[contracts.prime] write supply is not a function in the ABI"
            );
        }

        /// `calls` on a claimed contract compile but guard nothing and reach
        /// no agent, as the reference says.
        #[test]
        fn calls_on_a_claimed_contract_guard_nothing() {
            let m = manifest(
                "  chains: [base]\n",
                "contracts:\n  vault: { claim: { api: rust } }\ncalls:\n  vault: { functions: { supply: { to: $wallet } } }\n",
            )
            .unwrap();
            let vault = abi(&[("supply", &["address to"], &[])], &[]);
            let members = BTreeMap::from([("abi/vault.json".to_owned(), vault)]);
            let descriptor = m.descriptor(&members).unwrap().unwrap();
            let guards = descriptor
                .guards("alice/example", &members, &crate::EvaluatorIds)
                .unwrap();
            assert!(guards.writes.is_empty());
            let base = [aomi_sandbox::Chain::Evm(8453)];
            assert_eq!(descriptor.guidance("alice/example", &base), "");
        }

        #[test]
        fn the_answer_comes_from_a_contract_at_a_fixed_address() {
            let rest = "contracts:\n  registry:\n    claim: { api: rust }\n  atoken:\n    claim: { parent: registry }\npermissions:\n  http: [api.example.com]\n";
            let e = compiled(rest, &[]).unwrap_err();
            assert!(
                e.contains("claim.parent: registry has no fixed address"),
                "{e}"
            );
            let rest = "contracts:\n  atoken:\n    claim: { parent: nobody }\n";
            let e = compiled(rest, &[]).unwrap_err();
            assert!(
                e.contains("claim.parent: nobody is not a contracts label"),
                "{e}"
            );
        }

        #[test]
        fn an_address_rule_names_a_list_function() {
            let good = abi(&[("getAllATokens", &[], &["address[]"])], &[]);
            let bad = abi(&[("getAllATokens", &[], &["address"])], &[]);
            let rest = format!(
                "contracts:\n  provider: {{ abi: abi/provider.json, addresses: {{ base: {ADDR} }} }}\n  atoken:\n    claim: {{ address: provider.getAllATokens }}\n"
            );
            compiled(&rest, &[("abi/provider.json", good)]).unwrap();
            let e = compiled(&rest, &[("abi/provider.json", bad)]).unwrap_err();
            assert!(
                e.contains("claim.address: getAllATokens must take () and return address[]"),
                "{e}"
            );
        }

        #[test]
        fn a_watched_event_and_argument_are_in_the_abi() {
            let positions = abi(
                &[],
                &[("Collect", &["uint256 tokenId", "address recipient"])],
            );
            let rest = |arg: &str, event: &str| {
                format!(
                    "contracts:\n  positions: {{ abi: abi/positions.json, addresses: {{ base: {ADDR} }} }}\nportfolio:\n  watch:\n    positions:\n      {event}: {{ position: {arg} }}\n"
                )
            };
            let files = [("abi/positions.json", positions)];
            compiled(&rest("tokenId", "Collect"), &files).unwrap();
            let e = compiled(&rest("tokenId2", "Collect"), &files).unwrap_err();
            assert_eq!(e, "portfolio.watch.positions.Collect: no argument tokenId2");
            let e = compiled(&rest("tokenId", "Burn"), &files).unwrap_err();
            assert_eq!(e, "portfolio.watch.positions.Burn: no such event");
        }

        #[test]
        fn a_defined_token_at_a_listed_address_must_refer_to_it() {
            let usdc = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
            let m = manifest(
                "  chains: [base]\n",
                &format!(
                    "tokens:\n  my-usdc: {{ address: {{ base: \"{usdc}\" }}, symbol: MYUSDC, name: Mine, decimals: 6, price: market }}\n"
                ),
            )
            .unwrap();
            let listed = BTreeMap::from([(
                ("base".to_string(), usdc.to_ascii_lowercase()),
                "aomi/tokens:usdc".to_string(),
            )]);
            let e = m.check_tokens(&listed).unwrap_err().message;
            assert_eq!(
                e,
                format!("tokens.my-usdc: base \"{usdc}\" is aomi/tokens:usdc; refer to it")
            );
            assert!(m.check_tokens(&BTreeMap::new()).is_ok());

            // A3: a definition on its contract's address is checked at that
            // address; a Solana mint matches with its case kept.
            let jup = "JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN";
            let m = manifest(
                "  chains: [base, solana]\n",
                &format!(
                    "contracts:\n  usdc: {{ addresses: {{ base: \"{usdc}\" }} }}\n  jup: {{ addresses: {{ solana: \"{jup}\" }} }}\ntokens:\n  usdc: {{ symbol: USDC, name: USD Coin, decimals: 6 }}\n  jup: {{ symbol: JUP, name: Jupiter, decimals: 6 }}\n"
                ),
            )
            .unwrap();
            let e = m.check_tokens(&listed).unwrap_err().message;
            assert_eq!(
                e,
                format!("tokens.usdc: base \"{usdc}\" is aomi/tokens:usdc; refer to it")
            );
            let listed_jup = |mint: &str| {
                BTreeMap::from([(
                    ("solana".to_string(), mint.to_string()),
                    "aomi/tokens:jup".to_string(),
                )])
            };
            let e = m.check_tokens(&listed_jup(jup)).unwrap_err().message;
            assert!(e.starts_with("tokens.jup: solana"), "{e}");
            assert!(m.check_tokens(&listed_jup(&jup.to_lowercase())).is_ok());
        }

        #[test]
        fn an_address_of_the_wrong_shape_is_refused() {
            let e = compiled(
                "contracts:\n  pool:\n    addresses: { base: \"0x1234\" }\n",
                &[],
            )
            .unwrap_err();
            assert!(e.contains("[contracts.pool]"), "{e}");
            let e = compiled(
                "contracts:\n  pool:\n    addresses: { solana: \"0x0000000000000000000000000000000000000001\" }\n",
                &[],
            )
            .unwrap_err();
            assert!(e.contains("[contracts.pool]"), "{e}");
        }

        /// N1: a package declaring native coins (the token registry) serves
        /// each of its chains with exactly one, with an icon; an alias is a
        /// token at an address on each of the native coin's chains.
        #[test]
        fn a_served_chain_without_a_native_coin_is_refused() {
            const ETH: &str = "symbol: ETH, name: Ether, decimals: 18";
            const ARC: &str = "\"0x3600000000000000000000000000000000000000\"";
            let natives = |chains: &str, rest: &str| {
                let m =
                    manifest(&format!("  chains: [{chains}]\n"), rest).map_err(|e| e.message)?;
                m.descriptor(&BTreeMap::new()).map_err(|e| e.message)
            };
            let icon = "icon: icons/eth.svg";
            let price = "price: { market: \"coingecko:ethereum\" }";
            let ok = format!(
                "contracts:\n  eth: {{ addresses: {{ ethereum: native, base: native }} }}\ntokens:\n  eth: {{ {ETH}, {icon}, {price} }}\n"
            );
            let descriptor = natives("ethereum, base", &ok).unwrap().unwrap();
            let eth = &descriptor.contracts["eth"];
            assert_eq!(eth.address["base"], crate::contracts::NATIVE);
            let Some(crate::TokenEntry::Own(token)) = &eth.token else {
                panic!("an own token");
            };
            assert_eq!(token.price, Some(json!({ "market": "coingecko:ethereum" })));

            let e = natives("ethereum, base, solana", &ok).unwrap_err();
            assert_eq!(e, "natives: solana is served but has no native coin");
            let e = natives(
                "ethereum, base",
                &format!("contracts:\n  eth: {{ addresses: {{ ethereum: native, base: native }} }}\ntokens:\n  eth: {{ {ETH}, {price} }}\n"),
            )
            .unwrap_err();
            assert_eq!(e, "[contracts.eth] token: a native coin needs an icon");
            let e = natives(
                "ethereum",
                &format!("contracts:\n  eth: {{ addresses: {{ ethereum: native }} }}\n  weth: {{ addresses: {{ ethereum: native }} }}\ntokens:\n  eth: {{ {ETH}, {icon} }}\n  weth: {{ {ETH}, {icon} }}\n"),
            )
            .unwrap_err();
            assert_eq!(e, "natives: ethereum has two native coins (eth, weth)");
            let e = natives(
                "ethereum",
                &format!("contracts:\n  eth: {{ abi: abi/eth.json, addresses: {{ ethereum: native }} }}\ntokens:\n  eth: {{ {ETH}, {icon} }}\n"),
            )
            .unwrap_err();
            assert!(e.contains("is a token definition only"), "{e}");
            let e = natives(
                "ethereum",
                &format!("contracts:\n  eth: {{ addresses: {{ ethereum: native }} }}\ntokens:\n  eth: {{ {ETH}, {icon}, price: market }}\n"),
            )
            .unwrap_err();
            assert!(e.contains("priced by { market: id }"), "{e}");

            // Arc's USDC: the native coin, also a 6-decimal token at 0x3600….
            let arc = |alias_chains: &str| {
                natives(
                    "arc, arc-testnet",
                    &format!(
                        "contracts:\n  usdc-native: {{ addresses: {{ arc: native, arc-testnet: native }} }}\n  usdc-arc: {{ addresses: {{ {alias_chains} }} }}\ntokens:\n  usdc-native: {{ symbol: USDC, name: USD Coin, decimals: 18, icon: icons/usdc.svg, alias: usdc-arc }}\n  usdc-arc: {{ symbol: USDC, name: USD Coin, decimals: 6 }}\n"
                    ),
                )
            };
            arc(&format!("arc: {ARC}, arc-testnet: {ARC}")).unwrap();
            let e = arc(&format!("arc: {ARC}")).unwrap_err();
            assert!(
                e.contains("token alias usdc-arc: not a token with an address on each"),
                "{e}"
            );
            let e = natives(
                "base",
                &format!("contracts:\n  usdc: {{ addresses: {{ base: {ARC} }} }}\n  t: {{ addresses: {{ base: {ARC} }} }}\ntokens:\n  usdc: {{ symbol: USDC, name: USD Coin, decimals: 6 }}\n  t: {{ symbol: T, name: T, decimals: 6, alias: usdc }}\n"),
            )
            .unwrap_err();
            assert!(e.contains("only a native coin has an alias"), "{e}");
        }

        /// A7: token addresses, oracle feeds and listed claims go through the
        /// one address-map check, through pack.
        #[test]
        fn token_oracle_and_listed_addresses_are_checked_by_chain() {
            let pack = |rest: &str| {
                let dir = tempfile::tempdir().unwrap();
                std::fs::write(
                    dir.path().join("aomi.yaml"),
                    format!("package:\n  name: t\n  display_name: T\n  description: T.\n  version: 1.0.0\n  engine: ^2.0\n  chains: [base, solana]\n{rest}"),
                )
                .unwrap();
                crate::Bundle::pack(
                    dir.path(),
                    None,
                    &crate::EvaluatorIds,
                    &crate::BuiltBy::spec(),
                )
                .map(|_| ())
                .map_err(|e| e.message)
            };
            let usdc = "\"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\"";
            let jup = "\"JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN\"";
            const T: &str = "symbol: T, name: T, decimals: 6";
            pack(&format!("tokens:\n  usdc: {{ address: {{ base: {usdc} }}, {T}, price: market }}\n  jup: {{ address: {{ solana: {jup} }}, {T} }}\n")).unwrap();
            for (rest, error) in [
                (
                    format!("tokens:\n  t: {{ address: {{ base: \"0x1234\" }}, {T} }}\n"),
                    "tokens.t.address.base",
                ),
                (
                    format!("tokens:\n  t: {{ address: {{}}, {T} }}\n"),
                    "tokens.t.address: no address",
                ),
                (
                    format!("tokens:\n  t: {{ address: {{ ethereum: {usdc} }}, {T} }}\n"),
                    "ethereum is not in package.chains",
                ),
                (
                    format!("tokens:\n  t: {{ address: {{ solana: {usdc} }}, {T} }}\n"),
                    "tokens.t.address.solana",
                ),
                (
                    format!(
                        "tokens:\n  t: {{ address: {{ base: {usdc} }}, {T}, underlying: x, price: {{ oracle: {{ base: \"0x12\" }} }} }}\n"
                    ),
                    "tokens.t.price.oracle.base",
                ),
                (
                    format!(
                        "tokens:\n  t: {{ address: {{ solana: JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN }}, {T} }}\n"
                    ),
                    "in quotes",
                ),
                (
                    format!("contracts:\n  v:\n    claim: {{ address: {{ solana: [{usdc}] }} }}\n"),
                    "claim.address.solana",
                ),
                (
                    format!("contracts:\n  v:\n    claim: {{ address: {{ mars: [{usdc}] }} }}\n"),
                    "mars is not a known chain",
                ),
            ] {
                let e = pack(&rest).unwrap_err();
                assert!(e.contains(error), "{rest}: {e}");
            }
        }

        /// A2: token facts are in the descriptor, so the release's envelope
        /// (and the approval of it) binds them: the host's token loader reads
        /// them there, decimals per chain, and moving a token voids the
        /// approval.
        #[test]
        fn token_facts_are_bound_to_the_release_approval() {
            let pack = |usdc: &str| {
                let dir = tempfile::tempdir().unwrap();
                std::fs::write(
                    dir.path().join("aomi.yaml"),
                    format!("package:\n  name: t\n  display_name: T\n  description: T.\n  version: 1.0.0\n  engine: ^2.0\n  chains: [base, solana]\ncontracts:\n  ausdc: {{ addresses: {{ base: \"0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB\" }} }}\ntokens:\n  usdc: {{ address: {{ base: \"{usdc}\" }}, symbol: USDC, name: USD Coin, decimals: 6 }}\n  ausdc: {{ symbol: aBasUSDC, name: Aave Base USDC, decimals: {{ base: 6 }}, underlying: usdc, price: market }}\n  jup: {{ address: {{ solana: \"JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN\" }}, symbol: JUP, name: Jupiter, decimals: 6 }}\n"),
                )
                .unwrap();
                crate::Bundle::pack(
                    dir.path(),
                    None,
                    &crate::EvaluatorIds,
                    &crate::BuiltBy::spec(),
                )
                .unwrap()
            };
            let first = pack("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913");
            let d = first.descriptor().unwrap();
            let own = |label: &str| match &d.contracts[label].token {
                Some(crate::contracts::TokenEntry::Own(t)) => t.clone(),
                other => panic!("{label}: {other:?}"),
            };
            // A token-only label, and one on a contract's address.
            assert_eq!(
                d.contracts["usdc"].address["base"],
                "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"
            );
            assert_eq!(own("usdc").decimals.on("base"), Some(6));
            assert_eq!(
                d.contracts["ausdc"].address["base"],
                "0x4e65fe4dba92790696d040ac24aa414708f5c0ab"
            );
            assert_eq!(own("ausdc").price, Some(json!("market")));
            assert_eq!(own("jup").decimals.on("solana"), Some(6));
            assert_eq!(
                d.contracts["jup"].address["solana"],
                "JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN"
            );

            let approved = first.envelope();
            let moved = pack("0xaf88d065e77c8cC2239327C5EDb3A432268e5831").envelope();
            assert_ne!(approved.hash(), moved.hash());
            let approval = (Some(approved.hash()), Some(approved.json()));
            assert!(!crate::guards::Envelope::verified(
                (&moved.hash(), &moved.json()),
                (approval.0.as_deref(), approval.1.as_ref()),
            ));
            let same = pack("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913").envelope();
            assert_eq!(same.hash(), approved.hash());
        }

        #[test]
        fn enabling_managed_wallets_or_instant_requires_new_approval() {
            let envelope = |ask_only: Option<bool>| {
                let dir = tempfile::tempdir().unwrap();
                let mut manifest = String::from(
                    "package:\n  name: exchange\n  display_name: Exchange\n  description: Test.\n  version: 1.0.0\n  engine: ^2.2\n",
                );
                if let Some(ask_only) = ask_only {
                    manifest.push_str(&format!("wallet:\n  agent: true\n  default: ask\n  ask_only: {ask_only}\n  make_on: [connect]\n  note: Signs an approved order\n"));
                }
                std::fs::write(dir.path().join("aomi.yaml"), manifest).unwrap();
                crate::Bundle::pack(
                    dir.path(),
                    None,
                    &crate::EvaluatorIds,
                    &crate::BuiltBy::spec(),
                )
                .unwrap()
                .envelope()
            };
            let old = envelope(None);
            let ask = envelope(Some(true));
            let either = envelope(Some(false));
            assert!(old.json().get("wallet").is_none());
            assert_ne!(old.hash(), ask.hash());
            assert_ne!(ask.hash(), either.hash());
            let verified = |release: &crate::guards::Envelope,
                            approved: &crate::guards::Envelope| {
                let hash = format!("sha256:{}", approved.hash());
                crate::guards::Envelope::verified(
                    (&release.hash(), &release.json()),
                    (Some(&hash), Some(&approved.json())),
                )
            };
            assert!(!verified(&ask, &old));
            assert!(!verified(&either, &ask));
            // Even a narrower wallet requires a fresh review when its code changes.
            assert!(!verified(&ask, &either));
            assert!(verified(&ask, &ask));
            assert!(verified(&old, &ask));
        }

        /// A14: a token-only label works in a spender list; a rate names
        /// a view function of the token's ABI and its underlying a token.
        #[test]
        fn token_labels_and_rate_functions_resolve() {
            let usdc = "\"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\"";
            let vault = abi(&[("convertToAssets", &["uint256"], &["uint256"])], &[]);
            let rest = |rate: &str, underlying: &str| {
                format!(
                    "contracts:\n  pool: {{ addresses: {{ base: {ADDR} }} }}\n  ausdc: {{ abi: abi/ausdc.json, addresses: {{ base: \"0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB\" }} }}\ntokens:\n  usdc: {{ address: {{ base: {usdc} }}, symbol: USDC, name: USD Coin, decimals: 6 }}\n  ausdc: {{ symbol: aUSDC, name: Aave USDC, decimals: 6, underlying: {underlying}, price: {{ rate: {rate} }} }}\ncalls:\n  pool:\n    spender: [usdc]\n    functions: {{}}\n"
                )
            };
            let files = [("abi/ausdc.json", vault)];
            compiled(&rest("convertToAssets", "usdc"), &files).unwrap();
            let e = compiled(&rest("convertToAsset", "usdc"), &files).unwrap_err();
            assert!(
                e.contains("token price rate convertToAsset: no view function"),
                "{e}"
            );
            let e = compiled(&rest("convertToAssets", "usd"), &files).unwrap_err();
            assert!(
                e.contains("token underlying usd is not another token"),
                "{e}"
            );
        }

        #[test]
        fn debt_tokens_describe_liabilities_only() {
            let yaml = r#"tokens:
  unit: { address: { base: "0x0000000000000000000000000000000000000011" }, symbol: UNIT, name: Unit, decimals: 6 }
  owed: { address: { base: "0x0000000000000000000000000000000000000012" }, symbol: dUNIT, name: Unit debt, decimals: 6, tags: [debt], underlying: unit }
"#;
            compiled(yaml, &[]).unwrap();
            for invalid in [
                yaml.replace(", underlying: unit", ""),
                yaml.replace("[debt]", "[debt, policy]"),
                yaml.replace("[debt]", "[debt], price: market"),
            ] {
                assert!(compiled(&invalid, &[]).unwrap_err().contains("token debt"));
            }
        }

        /// A12: contract and token icons are checked as the package icon is.
        #[test]
        fn contract_and_token_icons_are_svgs() {
            let icon = std::fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../sandbox/tests/fixtures/icon.svg"
            ))
            .unwrap();
            let pack = |key: &str, bytes: &[u8]| {
                let dir = tempfile::tempdir().unwrap();
                std::fs::write(dir.path().join("pool.svg"), &icon).unwrap();
                std::fs::write(dir.path().join("t.svg"), &icon).unwrap();
                std::fs::write(dir.path().join(key), bytes).unwrap();
                std::fs::write(
                    dir.path().join("aomi.yaml"),
                    format!("package:\n  name: t\n  display_name: T\n  description: T.\n  version: 1.0.0\n  engine: ^2.0\n  chains: [base]\ncontracts:\n  pool: {{ addresses: {{ base: {ADDR} }}, icon: pool.svg }}\ntokens:\n  t: {{ address: {{ base: \"0x0000000000000000000000000000000000000002\" }}, symbol: T, name: T, decimals: 6, icon: t.svg }}\n"),
                )
                .unwrap();
                crate::Bundle::pack(
                    dir.path(),
                    None,
                    &crate::EvaluatorIds,
                    &crate::BuiltBy::spec(),
                )
                .map(|_| ())
                .map_err(|e| e.message)
            };
            pack("pool.svg", &icon).unwrap();
            let e = pack("pool.svg", b"not an svg").unwrap_err();
            assert!(e.starts_with("contracts.pool.icon pool.svg"), "{e}");
            let e = pack("t.svg", b"not an svg").unwrap_err();
            assert!(e.starts_with("tokens.t.icon t.svg"), "{e}");
        }

        #[test]
        fn a_claimed_contract_compiles_without_an_address() {
            let pair = abi(&[("token0", &[], &["address"])], &[]);
            let rest = format!(
                "contracts:\n  factory: {{ addresses: {{ base: {ADDR} }} }}\n  pair:\n    abi: abi/pair.json\n    claim: {{ parent: factory }}\n"
            );
            let m = manifest("  chains: [base]\n", &rest).unwrap();
            let members = BTreeMap::from([("abi/pair.json".to_string(), pair)]);
            let d = m.descriptor(&members).unwrap().unwrap();
            let pair = &d.contracts["pair"];
            assert!(pair.address.is_empty());
            assert_eq!(pair.reads, ["token0()"]);
            assert_eq!(
                pair.claim.as_ref().and_then(|c| c.parent.as_deref()),
                Some("factory")
            );
        }
    }
}
