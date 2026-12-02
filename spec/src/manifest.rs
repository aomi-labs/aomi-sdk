//! A package folder's whole `aomi.toml` (CONTRACT.md §8). The host-enforced
//! part is the sandbox's [`PackageConfig`]; this adds the Library card, skills
//! and guards, and checks the file against the bundle it ships in.

use std::collections::{BTreeMap, BTreeSet};

use aomi_sandbox::{Limits, PackageConfig, SecretOwner, SignatureKind, WORLD};
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::guards::Catalogue;
use crate::icon::check_icon;
use crate::onchain::{Contract, DESCRIPTOR, Descriptor};
use crate::vocabulary::{CHAINS, TAGS, family, word};
use crate::{RejectionCode, ReleaseRejection, check_path, is_name};

pub(crate) const MANIFEST: &str = "aomi.toml";
pub(crate) const COMPONENT: &str = "package.wasm";
/// `[package] world` before SDK 8: read in stored releases only.
pub(crate) const OLD_WORLD: &str = "contract";

#[derive(Clone, Debug)]
pub struct PackageManifest {
    pub config: PackageConfig,
    /// The Library name, `[package] name` when unset.
    pub display_name: Option<String>,
    pub description: String,
    /// Path of the Library icon in the bundle: an SVG [`check_icon`] accepts.
    pub icon: Option<String>,
    /// `[package] world`: the `aomi:package` world version.
    pub world: u32,
    /// Written as `[package] contract`, the name before SDK 8: a stored
    /// release (row or bundle) still reads, unchanged; packing and the
    /// release check refuse it, so nothing new is written so.
    pub old_world_key: bool,
    /// Chain words from [`CHAINS`]; `None` for a chain-neutral package.
    pub chains: Option<Vec<String>>,
    /// Words from [`TAGS`].
    pub tags: Vec<String>,
    pub skills: Vec<Skill>,
    /// Path of `guards.json` in the bundle (GUARDS.md §3).
    pub guards: Option<String>,
    /// `[onchain.<label>]` sections, by label (D2).
    pub onchain: BTreeMap<String, Contract>,
    /// The file as written, as JSON, with the default `chains`: the release
    /// row's manifest.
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
    /// The `aomi:package` world version the package is built against: 1.
    world: u32,
    /// Chain names, or `evm` / `svm` for any chain of that family; omit for
    /// a chain-neutral package.
    chains: Option<Vec<String>>,
    /// What the package is for, from a fixed list.
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    skills: Vec<Skill>,
    /// Path of `guards.json`.
    guards: Option<String>,
}

impl PackageManifest {
    /// The JSON Schema of a package's `aomi.toml`, for editors (Taplo): the
    /// sandbox's keys and the rest, each from its Rust types.
    pub fn schema() -> Value {
        let mut generator = SchemaSettings::draft07().into_generator();
        let config = generator.subschema_for::<PackageConfig>();
        let card = generator.subschema_for::<Card>();
        json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "title": "aomi.toml",
            "allOf": [config, card],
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

    pub fn parse(text: &str) -> Result<Self, ReleaseRejection> {
        let value = toml::from_str(text).map_err(|e| invalid(format!("{MANIFEST}: {e}")))?;
        Self::read(value)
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
        // A release stored before SDK 8 names `world` `contract`; its row
        // and bundle keep that spelling, so the digest and the row match.
        let mut card = value.clone();
        let old_world_key = value
            .get("package")
            .and_then(|p| p.get(OLD_WORLD))
            .is_some();
        if let Some(package) = card.get_mut("package").and_then(toml::Value::as_table_mut)
            && let Some(alias) = package.remove(OLD_WORLD)
        {
            package.entry("world").or_insert(alias);
        }
        let Card { package, onchain } = card.try_into().map_err(invalid)?;
        if let Some(label) = onchain.keys().find(|l| !is_name(l) || *l == "wallet") {
            return Err(self::invalid(format!(
                "[onchain.{label}] the label must be [a-z0-9-] and not wallet"
            )));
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
            world: package.world,
            old_world_key,
            chains,
            tags: package.tags,
            skills: package.skills,
            guards: package.guards,
            onchain,
            json,
        })
    }

    /// The bundle members the file declares, itself included: its assets
    /// and, with `[onchain]`, each interface file and the compiled
    /// `descriptor.json`. The component is optional: a package without one
    /// has no tools.
    pub fn members(&self) -> BTreeSet<String> {
        let mut members = BTreeSet::from([MANIFEST.to_owned()]);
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

    /// The declared members the bundle may lack: the interfaces of entries
    /// that are only an address, unless an asset.
    pub(crate) fn optional(&self) -> BTreeSet<String> {
        let mut optional: BTreeSet<String> = (self.onchain.iter())
            .filter(|(_, contract)| contract.address_only())
            .filter_map(|(label, contract)| contract.interface(label))
            .collect();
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
        let chains = self.chains.as_deref().unwrap_or_default();
        Descriptor::compile(&self.onchain, chains, members)
            .map(Some)
            .map_err(invalid)
    }

    /// The icon, skill and guards paths.
    fn assets(&self) -> impl Iterator<Item = &str> {
        self.icon
            .as_deref()
            .into_iter()
            .chain(self.skills.iter().map(|skill| skill.path.as_str()))
            .chain(self.guards.as_deref())
    }

    /// Refuses the pre-SDK 8 `[package] contract`: what is packed or
    /// published now says `world`. Only stored releases read it.
    pub(crate) fn new_release(&self) -> Result<(), ReleaseRejection> {
        match self.old_world_key {
            true => Err(invalid(format!(
                "[package] {OLD_WORLD} is the name before SDK 8; write world = {}",
                self.world
            ))),
            false => Ok(()),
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
        if self.world != WORLD {
            return Err(ReleaseRejection::new(
                RejectionCode::ContractMismatch,
                format!("world {}; this host runs {WORLD}", self.world),
            ));
        }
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
            if [MANIFEST, COMPONENT, DESCRIPTOR].contains(&path) {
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
        for (i, chain) in chains.iter().enumerate() {
            if family(chain).is_none() {
                return Err(format!("[package] chain {chain:?} is not a known chain"));
            }
            if chains[..i].contains(chain) {
                return Err(format!("[package] chain {chain} is listed twice"));
            }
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
                chain == "evm"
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
        chains.is_array().then(|| entries(chains))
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
