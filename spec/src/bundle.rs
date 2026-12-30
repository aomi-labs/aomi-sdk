//! The release bundle: a plain tar of the members a package's `aomi.yaml`
//! declares, in one canonical form, so its sha256 is the release digest.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::guards::{
    Catalogue, Contracts, Domain, Envelope, PackageGuards, Signature, Slot, SlotUse,
};
use crate::tool_schema::{normalize_tool_schema, tool_schema_provider_error, with_wallet_arg};
use aomi_sandbox::bindings::aomi::package::types::{ToolAudience as WitAudience, ToolDef};
use aomi_sandbox::{ErrorCode, PackageModule, Sandbox, output_schema_error, split_tool_schema};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::contracts::{DESCRIPTOR, Descriptor, TokenRegistry};
use crate::manifest::{COMPONENT, MANIFEST, MIGRATE, OLD_MANIFEST};
use crate::provenance::{BuiltBy, PROVENANCE, Provenance};
use crate::{PackageManifest, RejectionCode, ReleaseRejection, check_path};

/// The bundle cap (CONTRACT.md §9).
pub const BUNDLE_CAP: usize = 10 * 1024 * 1024;
/// How long publish may spend compiling the component (CONTRACT.md §9).
pub const COMPILE_LIMIT: Duration = Duration::from_secs(60);
/// The host's argument naming which transaction of a batch commit a
/// continuation follows.
pub const SOURCE_TX_ARG: &str = "source_tx_id";

/// An opened, validated bundle, with the catalogue its guards are checked
/// against.
pub struct Bundle {
    catalogue: &'static dyn Catalogue,
    bytes: Vec<u8>,
    digest: String,
    manifest: PackageManifest,
    descriptor: Option<Descriptor>,
    provenance: Option<Provenance>,
    members: BTreeMap<String, Vec<u8>>,
}

/// What a release row stores.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub package: String,
    /// sha256 (hex) of the bundle bytes.
    pub digest: String,
    pub size: u64,
    /// `[package] version`.
    pub version: String,
    /// `[package] engine`, as written.
    pub engine: String,
    /// The WIT manifest's `contract`: the `aomi:package` major.
    pub contract: u32,
    /// What built the bundle (`provenance.json`).
    pub provenance: Provenance,
    /// `describe()` tools, in order.
    pub tools: Vec<Tool>,
    pub envelope_hash: String,
    pub envelope: Envelope,
    /// The manifest's sections as JSON (see `PackageManifest::json`).
    pub manifest: Value,
    /// `guards.json`, checked against the catalogue; stored on the release
    /// row for the runtime and the Commit Service.
    pub guards: Option<PackageGuards>,
    pub metadata: Metadata,
}

impl Release {
    /// Where `aomi-build-core check` keeps a package folder's release, for
    /// a backend that runs the folder from `--packages-dir`.
    pub const PREPARED: &str = ".aomi-release.json";
}

/// What the runtime reads from the release row instead of opening the
/// bundle: each skill's text by its declared path, and the compiled
/// `[contracts]` descriptor whole (the archived `descriptor.json` leaves out
/// what the review reads).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Metadata {
    pub version: u32,
    /// Checked exports, absent for releases before reader indexing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readers: Option<Vec<(String, Option<String>)>>,
    /// Imported reader release digests, keyed by local contract label.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reader_pins: BTreeMap<String, String>,
    pub skills: BTreeMap<String, String>,
    pub descriptor: Option<Descriptor>,
}

impl Metadata {
    pub const VERSION: u32 = 1;

    /// The stored form, refused unless it is this version's.
    pub fn stored(value: &Value) -> Result<Self, String> {
        let metadata: Self = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        if metadata.version != Self::VERSION {
            return Err(format!("metadata version {}", metadata.version));
        }
        Ok(metadata)
    }
}

/// One `describe()` tool definition, as stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    /// Short name; the host exposes `<package>_<name>`.
    pub name: String,
    pub description: String,
    /// The arguments, without the output schema.
    pub schema: Value,
    /// The JSON Schema of what the tool returns: its `data` value, or the
    /// summary of a `stage` or `sign`. `None` for a component built before
    /// output schemas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    pub audience: ToolAudience,
    pub continuation: bool,
    /// The tool's `WRITES`: `None` is unclassified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writes: Option<bool>,
    /// The tool's `ICON`: a bundle path; the package icon when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

impl Tool {
    /// The stored form of a `describe()` tool. A provider schema no model
    /// provider takes is refused here, as registration would refuse it, and so
    /// is an output schema that is invalid or states no structure.
    pub fn new(def: &ToolDef) -> Result<Self, ReleaseRejection> {
        let invalid = |reason: String| {
            ReleaseRejection::new(
                RejectionCode::ToolsInvalid,
                format!("tool {} schema: {reason}", def.name),
            )
        };
        // `PackageModule` has checked it is a JSON object.
        let schema = serde_json::from_str(&def.schema).unwrap_or_default();
        let (schema, output_schema) = split_tool_schema(schema);
        if let Some(output) = &output_schema {
            if let Some(reason) = output_schema_error(output) {
                return Err(invalid(reason));
            }
            jsonschema::validator_for(output)
                .map_err(|e| invalid(format!("the output schema: {e}")))?;
        }
        let tool = Self {
            name: def.name.clone(),
            description: def.description.clone(),
            schema,
            output_schema,
            audience: match def.audience {
                WitAudience::Model => ToolAudience::Model,
                WitAudience::Direct => ToolAudience::Direct,
            },
            continuation: def.continuation,
            writes: def.writes,
            icon: def.icon.clone(),
        };
        if let Some(reason) = tool_schema_provider_error(&tool.parameters()) {
            return Err(invalid(reason));
        }
        Ok(tool)
    }

    /// What the provider sees: the guest schema with `wallet_id` and, for a
    /// continuation, the host's required `commit_id` and optional
    /// `source_tx_id`, normalized.
    pub fn parameters(&self) -> Value {
        let mut schema = self.schema.clone();
        if self.continuation
            && let Some(object) = schema.as_object_mut()
        {
            if let Some(properties) = object
                .entry("properties")
                .or_insert_with(|| json!({}))
                .as_object_mut()
            {
                properties.insert(
                    "commit_id".to_owned(),
                    json!({ "type": "string", "description": "The commit this follow-up continues." }),
                );
                properties.insert(
                    SOURCE_TX_ARG.to_owned(),
                    json!({
                        "type": "string",
                        "description": "The transaction of a batch commit this follows, when the batch holds more than one follow-up.",
                    }),
                );
            }
            if let Some(required) = object
                .entry("required")
                .or_insert_with(|| json!([]))
                .as_array_mut()
            {
                required.push(json!("commit_id"));
            }
        }
        normalize_tool_schema(with_wallet_arg(schema))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolAudience {
    Model,
    Direct,
}

/// A bundle that passed the release check: the row and the loaded module,
/// `None` for a text-only package.
pub struct CheckedRelease {
    pub release: Release,
    pub module: Option<PackageModule>,
}

pub(crate) fn read_member(file: &Path, path: &str) -> Result<Vec<u8>, ReleaseRejection> {
    let failed = |e: std::io::Error| bundle_invalid(format!("{path}: {e}"));
    let meta = std::fs::symlink_metadata(file).map_err(failed)?;
    if !meta.is_file() {
        return Err(bundle_invalid(format!("{path} is not a regular file")));
    }
    if meta.len() > BUNDLE_CAP as u64 {
        return Err(too_large(meta.len() as usize));
    }
    std::fs::read(file).map_err(failed)
}

impl Bundle {
    /// Packs the members `folder/aomi.yaml` declares; every other file in the
    /// folder is left out. The component comes from `wasm` when given (a
    /// build output), else from `folder/package.wasm`; a folder with neither
    /// packs a text-only package. `descriptor.json` is compiled here, and
    /// `provenance.json` written from `built_by` and what the component
    /// imports, which must be within `[package] engine` and served by this
    /// host.
    pub fn pack(
        folder: &Path,
        wasm: Option<&Path>,
        catalogue: &'static dyn Catalogue,
        built_by: &BuiltBy,
    ) -> Result<Self, ReleaseRejection> {
        let read = |path: &str| {
            let file = match wasm {
                Some(wasm) if path == COMPONENT => wasm.to_path_buf(),
                _ => folder.join(path),
            };
            read_member(&file, path)
        };
        if !folder.join(MANIFEST).exists() && folder.join(OLD_MANIFEST).exists() {
            return Err(ReleaseRejection::new(
                RejectionCode::ManifestInvalid,
                MIGRATE,
            ));
        }
        let toml = read(MANIFEST)?;
        let manifest = PackageManifest::parse(manifest_text(&toml)?)?;
        manifest.new_release()?;
        let mut members = BTreeMap::from([(MANIFEST.to_owned(), toml)]);
        let optional = manifest.optional();
        for path in manifest.members() {
            if [MANIFEST, DESCRIPTOR, PROVENANCE].contains(&path.as_str()) {
                continue;
            }
            check_path(&path).map_err(bundle_invalid)?;
            if optional.contains(&path) && std::fs::symlink_metadata(folder.join(&path)).is_err() {
                continue;
            }
            let bytes = read(&path)?;
            members.insert(path, bytes);
        }
        if let Some(descriptor) = manifest.descriptor(&members)? {
            members.insert(DESCRIPTOR.to_owned(), descriptor.bytes(&members));
        }
        if wasm.is_some() || folder.join(COMPONENT).exists() {
            members.insert(COMPONENT.to_owned(), read(COMPONENT)?);
        }
        let component = members.get(COMPONENT).map(Vec::as_slice);
        let provenance = Provenance::of(&manifest, component, built_by)?;
        members.insert(PROVENANCE.to_owned(), provenance.bytes());
        let bundle = Self::open(encode(&members)?, catalogue)?;
        // The publisher only names the rows.
        bundle.guards("")?;
        Ok(bundle)
    }

    /// Reads and validates a bundle: regular files only, safe unique paths,
    /// exactly the declared members and an optional component, a valid
    /// manifest whose `engine` this host serves, a canonical
    /// `provenance.json` when there is one (a release stored before
    /// versioning has none), and the canonical form.
    pub fn open(
        bytes: Vec<u8>,
        catalogue: &'static dyn Catalogue,
    ) -> Result<Self, ReleaseRejection> {
        if bytes.len() > BUNDLE_CAP {
            return Err(too_large(bytes.len()));
        }
        let members = read_tar(&bytes, false)?;
        if !members.contains_key(MANIFEST) && members.contains_key(OLD_MANIFEST) {
            return Err(ReleaseRejection::new(
                RejectionCode::ManifestInvalid,
                MIGRATE,
            ));
        }
        let toml = members
            .get(MANIFEST)
            .ok_or_else(|| bundle_invalid(format!("no {MANIFEST}")))?;
        let manifest = PackageManifest::parse(manifest_text(toml)?)?;
        let descriptor = manifest.validate(&members, catalogue)?;
        let provenance = (members.get(PROVENANCE))
            .map(|bytes| Provenance::read(bytes))
            .transpose()?;
        if encode(&members)? != bytes {
            return Err(bundle_invalid(
                "not in canonical form (sorted members, fixed metadata); pack it again",
            ));
        }
        Ok(Self {
            catalogue,
            digest: sha256(&bytes),
            bytes,
            manifest,
            descriptor,
            provenance,
            members,
        })
    }

    /// Reads an ordinary tar of a package folder (any member order and
    /// metadata, directory entries and a `./` prefix allowed), with the same
    /// member rules as [`Bundle::open`], and re-packs it canonically.
    pub fn from_tar(
        bytes: &[u8],
        catalogue: &'static dyn Catalogue,
    ) -> Result<Self, ReleaseRejection> {
        if bytes.len() > BUNDLE_CAP {
            return Err(too_large(bytes.len()));
        }
        Self::open(encode(&read_tar(bytes, true)?)?, catalogue)
    }

    /// sha256 (hex) of the bundle bytes: the release digest.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn manifest(&self) -> &PackageManifest {
        &self.manifest
    }

    /// Bind this in-memory release to its current registry name before loading
    /// its tools and secrets. The archived manifest and bundle bytes stay intact.
    pub fn with_runtime_name(mut self, name: &str) -> Self {
        name.clone_into(&mut self.manifest.config.package.name);
        self
    }

    /// The component; `None` for a text-only package, which has no tools.
    pub fn wasm(&self) -> Option<&[u8]> {
        self.member(COMPONENT)
    }

    /// The compiled `[contracts]` sections; `None` without any.
    pub fn descriptor(&self) -> Option<&Descriptor> {
        self.descriptor.as_ref()
    }

    /// What built the bundle; `None` for a release stored before
    /// versioning.
    pub fn provenance(&self) -> Option<&Provenance> {
        self.provenance.as_ref()
    }

    /// A declared member's bytes, such as a skill file.
    pub fn member(&self, path: &str) -> Option<&[u8]> {
        self.members.get(path).map(Vec::as_slice)
    }

    /// The release row's [`Metadata`]. [`Bundle::open`] has read every
    /// skill file as UTF-8 text.
    pub fn metadata(&self) -> Metadata {
        let skills = self.manifest.skills.iter().map(|skill| {
            let text = String::from_utf8_lossy(&self.members[&skill.path]);
            (skill.path.clone(), text.into_owned())
        });
        Metadata {
            version: Metadata::VERSION,
            readers: None,
            reader_pins: BTreeMap::new(),
            skills: skills.collect(),
            descriptor: self.descriptor.clone(),
        }
    }

    /// Its tokens against `registry`, the live verified release of
    /// [`TOKEN_REGISTRY`]: a token it defines at a listed address must refer
    /// to it, and each reference is a listed token. The registry's own
    /// release is not held against itself, and an empty registry (a local
    /// check given no list) holds nothing.
    pub fn check_tokens(
        &self,
        publisher: &str,
        registry: &TokenRegistry,
    ) -> Result<(), ReleaseRejection> {
        if registry.is_empty() || self.id(publisher) == crate::contracts::TOKEN_REGISTRY {
            return Ok(());
        }
        self.manifest.check_tokens(&registry.listed)?;
        if let Some(descriptor) = &self.descriptor {
            registry
                .check_references(descriptor)
                .map_err(|e| ReleaseRejection::new(RejectionCode::ManifestInvalid, e))?;
        }
        Ok(())
    }

    /// `publisher`'s package id for this bundle, `<publisher>/<name>`.
    fn id(&self, publisher: &str) -> String {
        format!("{publisher}/{}", self.manifest.config.package.name)
    }

    /// What the bundle's `[contracts]` entries compile to, under the package
    /// id `<publisher>/<name>`, with its `guards.json` evaluators and tables
    /// beside them when it has one: a package can name evaluators `[contracts]`
    /// cannot declare (a Solana program's) and still add writes. Building
    /// and publishing check this; opening a stored bundle does not, so a new
    /// rule never locks an old release.
    pub fn guards(&self, publisher: &str) -> Result<Option<PackageGuards>, ReleaseRejection> {
        let invalid = |e: String| ReleaseRejection::new(RejectionCode::ManifestInvalid, e);
        let id = self.id(publisher);
        let compiled = (self.descriptor.as_ref())
            .map(|descriptor| descriptor.guards(&id, &self.members, self.catalogue))
            .transpose()
            .map_err(invalid)?;
        match &self.manifest.guards {
            Some(path) => {
                let named = PackageGuards::parse(&self.members[path], self.catalogue)
                    .map_err(|e| invalid(format!("{path}: {e:#}")))?;
                Ok(Some(PackageGuards {
                    evaluators: named.evaluators,
                    tables: named.tables,
                    ..compiled.unwrap_or_default()
                }))
            }
            None => Ok(compiled),
        }
    }

    /// The capability envelope this bundle declares (GUARDS.md A2). With
    /// `[contracts]` it also holds the verification boundary (D6): the
    /// descriptor, the interface files and the chains. The row stores
    /// [`Bundle::bound_envelope`].
    pub fn envelope(&self) -> Envelope {
        let config = &self.manifest.config;
        let secrets = config.secrets.iter().map(|slot| {
            let used = if let Some(header) = &slot.header {
                SlotUse::Header {
                    header: header.to_ascii_lowercase(),
                    format: slot.format.clone(),
                }
            } else if let Some(query) = &slot.query {
                SlotUse::Query {
                    query: query.clone(),
                }
            } else if slot.hmac {
                SlotUse::Hmac {
                    hmac: slot.encoding,
                }
            } else {
                SlotUse::Reveal { reveal: true }
            };
            Slot {
                name: slot.name.clone(),
                owner: slot.owner,
                used,
                hosts: slot.hosts.clone(),
            }
        });
        let signatures = config.capabilities.signatures.iter().map(|signature| {
            let domains = signature.domains.iter().map(|domain| Domain {
                chain_id: domain.chain_id,
                verifying_contract: domain
                    .verifying_contract
                    .as_ref()
                    .map(|address| address.to_ascii_lowercase()),
                name: domain.name.clone(),
                version: domain.version.clone(),
            });
            Signature {
                kind: signature.kind,
                domains: domains.collect(),
                primary_types: signature.primary_types.clone(),
            }
        });
        let guards = self
            .manifest
            .guards
            .as_ref()
            .map(|path| self.members[path].as_slice());
        let contracts = self.descriptor.as_ref().map(|descriptor| Contracts {
            descriptor: sha256(&self.members[DESCRIPTOR]),
            interfaces: descriptor
                .contracts
                .values()
                .filter_map(|contract| contract.interface.as_ref())
                .map(|path| {
                    // The interface parsed as JSON when the descriptor compiled.
                    let json: Value =
                        serde_json::from_slice(&self.members[path]).unwrap_or_default();
                    let canonical = serde_json_canonicalizer::to_vec(&json).unwrap_or_default();
                    (path.clone(), sha256(&canonical))
                })
                .collect(),
            chains: self.manifest.chains.clone().unwrap_or_default(),
        });
        Envelope {
            wallet: config.wallet.clone(),
            service_release: config.wallet.as_ref().map(|_| self.digest().to_owned()),
            ..Envelope::new(
                config.network.hosts.iter().cloned(),
                secrets,
                config.capabilities.transactions.iter().copied(),
                signatures,
                guards,
                contracts,
            )
        }
        .with_readers(&config.readers)
    }

    /// The envelope a release row of this bundle stores: binding `guards`,
    /// compiled for its publisher, and its descriptor, as the row stores
    /// them in its metadata.
    pub fn bound_envelope(&self, guards: Option<&PackageGuards>) -> Envelope {
        let descriptor = self.descriptor.as_ref().map(|d| json!(d));
        let guards = guards.map(|g| json!(g));
        self.envelope()
            .with_derived(guards.as_ref(), descriptor.as_ref())
    }

    /// The release check: holds the component's imports against `engine`
    /// and `provenance.json`, compiles it within [`COMPILE_LIMIT`], links
    /// it, runs and validates `describe()`, and returns the release row of
    /// `publisher`'s package with the loaded module. A text-only package
    /// has no tools. A manifest without `version`, or naming `engine` by an
    /// old key, is refused: only a stored release reads that way
    /// ([`Bundle::open`]). Its tokens are held against `tokens`
    /// ([`Bundle::check_tokens`]).
    pub async fn check(
        &self,
        sandbox: &Sandbox,
        publisher: &str,
        tokens: &TokenRegistry,
    ) -> Result<CheckedRelease, ReleaseRejection> {
        self.manifest.new_release()?;
        self.check_tokens(publisher, tokens)?;
        let component = self.wasm();
        let imports = match component {
            Some(wasm) => crate::version::interfaces(wasm)?,
            None => Vec::new(),
        };
        let manifest = &self.manifest;
        crate::version::check_engine(&manifest.engine, &manifest.engine_text, &imports)?;
        let provenance = self.provenance.clone().ok_or_else(|| {
            crate::provenance::invalid(format!(
                "the bundle has no {PROVENANCE}; pack it with aomi-build-core 8 or later"
            ))
        })?;
        provenance.matches(component)?;
        let (contract, tools, readers, module) = match component {
            Some(wasm) => {
                let marked = self.compiled_descriptor(wasm)?;
                let module = self.load(sandbox, wasm, publisher).await?;
                let manifest = module.manifest();
                let tools: Vec<Tool> = manifest
                    .tools
                    .iter()
                    .map(Tool::new)
                    .collect::<Result<_, _>>()?;
                // Its tools could prepare calls to contracts no descriptor checks.
                if !marked && self.descriptor.is_some() && !tools.is_empty() {
                    return Err(stale_descriptor());
                }
                let readers: Vec<(String, Option<String>)> = (manifest.readers.iter())
                    .map(|r| (r.name.clone(), r.part.clone()))
                    .collect();
                (manifest.contract, tools, readers, Some(module))
            }
            None => (aomi_sandbox::WORLD, Vec::new(), Vec::new(), None),
        };
        self.manifest.check_readers(&readers)?;
        // A tool's icon is a bundle member the manifest already declares
        // (the package icon, an asset), checked as the package icon is.
        for tool in &tools {
            let Some(icon) = &tool.icon else { continue };
            let bytes = self.members.get(icon).ok_or_else(|| {
                ReleaseRejection::new(
                    RejectionCode::ToolsInvalid,
                    format!("tool {} ICON {icon} is not in the bundle", tool.name),
                )
            })?;
            crate::icon::check_icon(icon, bytes).map_err(|e| {
                ReleaseRejection::new(
                    RejectionCode::ToolsInvalid,
                    format!("tool {} ICON {icon}: {e}", tool.name),
                )
            })?;
        }
        let stored = self.release_manifest(&tools);
        let guards = self.guards(publisher)?;
        let envelope = self.bound_envelope(guards.as_ref());
        let release = Release {
            package: self.manifest.config.package.name.clone(),
            digest: self.digest.clone(),
            size: self.bytes.len() as u64,
            version: (manifest.version.as_ref())
                .map(ToString::to_string)
                .unwrap_or_default(),
            engine: manifest.engine_text.clone(),
            contract,
            provenance,
            tools,
            envelope_hash: envelope.hash(),
            envelope,
            manifest: stored,
            guards,
            metadata: Metadata {
                readers: Some(readers),
                ..self.metadata()
            },
        };
        Ok(CheckedRelease { release, module })
    }

    /// Reconstructs the manifest persisted alongside the checked tool definitions.
    pub fn release_manifest(&self, tools: &[Tool]) -> Value {
        // The release row's manifest carries each tool's class and icon
        // where the stored readers look (`tools.<name>.writes`, `.icon`).
        let mut stored = self.manifest.json.clone();
        for tool in tools {
            if let Some(writes) = tool.writes {
                stored["tools"][&tool.name]["writes"] = json!(writes);
            }
            if let Some(icon) = &tool.icon {
                stored["tools"][&tool.name]["icon"] = json!(icon);
            }
        }
        stored
    }

    /// A component built with `aomi_sdk::contracts!()` carries the sha256 of
    /// the `descriptor.json` it compiled from. It must be this bundle's, or
    /// its calls target contracts the release no longer describes. Returns
    /// whether the component carries one.
    fn compiled_descriptor(&self, wasm: &[u8]) -> Result<bool, ReleaseRejection> {
        const MARK: &[u8] = b"aomi-descriptor-sha256:";
        let ours = self.members.get(DESCRIPTOR).map(|bytes| sha256(bytes));
        let compiled: Vec<_> = (wasm.windows(MARK.len()).enumerate())
            .filter(|(_, window)| *window == MARK)
            .map(|(at, _)| wasm.get(at + MARK.len()..at + MARK.len() + 64))
            .collect();
        match compiled
            .iter()
            .any(|c| *c != ours.as_deref().map(str::as_bytes))
        {
            true => Err(stale_descriptor()),
            false => Ok(!compiled.is_empty()),
        }
    }

    /// Compiles `wasm` within [`COMPILE_LIMIT`], links it and runs
    /// `describe()`, pacing its HTTP under `publisher`'s package id as a
    /// runtime load does.
    async fn load(
        &self,
        sandbox: &Sandbox,
        wasm: &[u8],
        publisher: &str,
    ) -> Result<PackageModule, ReleaseRejection> {
        let started = Instant::now();
        let compiled = sandbox
            .precompile(wasm)
            .map_err(|e| ReleaseRejection::new(RejectionCode::NotAComponent, e.message))?;
        let took = started.elapsed();
        if took > COMPILE_LIMIT {
            return Err(ReleaseRejection::new(
                RejectionCode::CompileTooSlow,
                format!(
                    "compile took {}s; the limit is {}s",
                    took.as_secs(),
                    COMPILE_LIMIT.as_secs()
                ),
            ));
        }
        let digest = sha256(wasm);
        let config = self.manifest.config.clone();
        let pace_key = self.id(publisher);
        // SAFETY: `compiled` is `Sandbox::precompile` output made just above,
        // held only in this function's memory.
        unsafe { PackageModule::precompiled(sandbox, digest, &compiled, config, pace_key) }
            .await
            .map_err(load_rejection)
    }
}

fn stale_descriptor() -> ReleaseRejection {
    ReleaseRejection::new(
        RejectionCode::ManifestInvalid,
        "the component was not compiled from this descriptor.json with aomi_sdk::contracts!(): run aomi build gen, then build again",
    )
}

/// The sandbox reports every load failure as `contract_mismatch`; its
/// `describe():` messages are the tool checks, except the world version.
fn load_rejection(error: aomi_sandbox::Error) -> ReleaseRejection {
    let code = match error.message.strip_prefix("describe(): ") {
        Some(rest) if rest.starts_with("world ") => RejectionCode::ContractMismatch,
        Some(_) => RejectionCode::ToolsInvalid,
        None if error.code == ErrorCode::ContractMismatch => RejectionCode::ContractMismatch,
        // describe() trapped, timed out or ran out of memory.
        None => RejectionCode::ToolsInvalid,
    };
    ReleaseRejection::new(code, error.to_string())
}

/// Read regular members within the upload budget. Ordinary uploads also
/// allow directory metadata and a leading `./`.
fn read_tar(bytes: &[u8], ordinary: bool) -> Result<BTreeMap<String, Vec<u8>>, ReleaseRejection> {
    const MAX_ENTRIES: usize = 1024;
    let failed = |e: std::io::Error| bundle_invalid(format!("tar: {e}"));
    let mut archive = tar::Archive::new(bytes);
    let mut members = BTreeMap::new();
    let mut remaining = BUNDLE_CAP;
    for (index, entry) in archive.entries().map_err(failed)?.enumerate() {
        if index >= MAX_ENTRIES {
            return Err(bundle_invalid(format!(
                "more than {MAX_ENTRIES} tar entries"
            )));
        }
        let entry = entry.map_err(failed)?;
        let kind = entry.header().entry_type();
        if ordinary
            && matches!(
                kind,
                tar::EntryType::Directory | tar::EntryType::XGlobalHeader
            )
        {
            continue;
        }
        let path = String::from_utf8(entry.path_bytes().into_owned())
            .map_err(|_| bundle_invalid("a member path is not UTF-8"))?;
        let path = if ordinary {
            path.strip_prefix("./").unwrap_or(&path)
        } else {
            &path
        };
        if kind != tar::EntryType::Regular {
            return Err(bundle_invalid(format!(
                "member {path} is not a regular file"
            )));
        }
        check_path(path).map_err(bundle_invalid)?;
        let size = entry.size();
        if size > remaining as u64 {
            return Err(ReleaseRejection::new(
                RejectionCode::TooLarge,
                "unpacked bundle exceeds the byte limit",
            ));
        }
        let mut data = Vec::new();
        entry
            .take(remaining as u64 + 1)
            .read_to_end(&mut data)
            .map_err(failed)?;
        if data.len() > remaining {
            return Err(too_large(BUNDLE_CAP - remaining + data.len()));
        }
        if data.len() as u64 != size {
            return Err(bundle_invalid(format!("member {path} is truncated")));
        }
        remaining -= data.len();
        if members.insert(path.to_owned(), data).is_some() {
            return Err(bundle_invalid(format!("member {path} appears twice")));
        }
    }
    Ok(members)
}

/// The canonical tar: members sorted by path, regular files, mode 0644, owner
/// 0:0, mtime 0, no compression.
fn encode(members: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, ReleaseRejection> {
    let failed = |e: std::io::Error| bundle_invalid(format!("tar: {e}"));
    let mut builder = tar::Builder::new(Vec::new());
    for (path, data) in members {
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        builder
            .append_data(&mut header, path, data.as_slice())
            .map_err(failed)?;
    }
    builder.into_inner().map_err(failed)
}

fn manifest_text(bytes: &[u8]) -> Result<&str, ReleaseRejection> {
    std::str::from_utf8(bytes).map_err(|_| {
        ReleaseRejection::new(
            RejectionCode::ManifestInvalid,
            format!("{MANIFEST} is not UTF-8"),
        )
    })
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn bundle_invalid(message: impl Into<String>) -> ReleaseRejection {
    ReleaseRejection::new(RejectionCode::BundleInvalid, message)
}

fn too_large(size: usize) -> ReleaseRejection {
    ReleaseRejection::new(
        RejectionCode::TooLarge,
        format!("{size} bytes; a bundle is at most {BUNDLE_CAP}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guards::{EvaluatorIds, SupportedAction};

    /// A catalogue whose builtin evaluators cover no row: every `verify`
    /// write is unmatched.
    struct Uncovered;

    impl Catalogue for Uncovered {
        fn load(&self) -> anyhow::Result<()> {
            Ok(())
        }
        fn deployments(&self, _: &str, _: &[SupportedAction]) -> anyhow::Result<()> {
            Ok(())
        }
        fn shared_transfer(&self, _: u64, _: &str, _: &str) -> bool {
            false
        }
        fn has_row(&self, _: u64, _: &str, _: &str) -> bool {
            false
        }
        fn verifies(&self, _: &str, _: u64, _: &str, _: &str) -> bool {
            false
        }
        fn verifies_ix(&self, _: &str, _: &str, _: &[u8]) -> bool {
            false
        }
    }

    fn def(schema: &str) -> ToolDef {
        ToolDef {
            name: "swap".to_owned(),
            description: "Swap.".to_owned(),
            schema: schema.to_owned(),
            audience: WitAudience::Model,
            continuation: false,
            writes: None,
            icon: None,
        }
    }

    /// The Aave fixture with `yaml` for its manifest, its members as a
    /// stored bundle has them: `descriptor.json` compiled, nothing checked.
    fn stored_aave(yaml: &str, files: &[(&str, &str)]) -> Bundle {
        let folder = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/aave"));
        let manifest = PackageManifest::parse(yaml).unwrap();
        let mut members = BTreeMap::from([(MANIFEST.to_owned(), yaml.as_bytes().to_vec())]);
        for path in manifest.members() {
            let file = files.iter().find(|(name, _)| *name == path);
            if let Some((_, text)) = file {
                members.insert(path, text.as_bytes().to_vec());
            } else if ![MANIFEST, DESCRIPTOR, PROVENANCE].contains(&path.as_str()) {
                members.insert(path.clone(), std::fs::read(folder.join(&path)).unwrap());
            }
        }
        let descriptor = manifest.descriptor(&members).unwrap().unwrap();
        members.insert(DESCRIPTOR.to_owned(), descriptor.bytes(&members));
        Bundle::open(encode(&members).unwrap(), &Uncovered).unwrap()
    }

    /// What a release must meet when built does not stop a stored one from
    /// opening: an Aave whose `verify` names writes the builtin does not
    /// check opens, and fails when built or published, `guards.json` beside
    /// it or not.
    #[test]
    fn verify_is_checked_at_build_not_open() {
        let folder = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/aave"));
        let yaml = std::fs::read_to_string(folder.join("aomi.yaml"))
            .unwrap()
            .replace(
                "    spender: true\n",
                "    spender: true\n    guard: uniswap\n",
            );
        let mixed = yaml.replace("  engine: ", "  guards: guards.json\n  engine: ");
        let file = [("guards.json", r#"{"evaluators": [{"id": "evm/aave"}]}"#)];
        for bundle in [stored_aave(&yaml, &[]), stored_aave(&mixed, &file)] {
            let refused = bundle.guards("aomi").err().unwrap().message;
            assert!(refused.starts_with("verify does not check "), "{refused}");
        }
    }

    /// A `guards.json` beside `[contracts]` adds its evaluators to what the
    /// contracts compile to; it no longer drops their writes.
    #[test]
    fn guards_json_keeps_the_contracts_writes_beside_its_evaluators() {
        let folder = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/aave"));
        let yaml = std::fs::read_to_string(folder.join("aomi.yaml")).unwrap();
        let mixed = yaml.replace("  engine: ", "  guards: guards.json\n  engine: ");
        let file = [("guards.json", r#"{"evaluators": [{"id": "svm/jupiter"}]}"#)];
        let alone = stored_aave(&yaml, &[]).guards("aomi").unwrap().unwrap();
        let both = stored_aave(&mixed, &file).guards("aomi").unwrap().unwrap();
        assert!(!alone.writes.is_empty());
        assert_eq!(both.evaluators[0].id, "svm/jupiter");
        assert_eq!(
            (both.version, both.writes, both.spenders),
            (alone.version, alone.writes, alone.spenders)
        );
    }

    /// A release published with TypeScript opens to the manifest its row
    /// stores; the same folder no longer packs.
    #[test]
    fn a_published_release_with_typescript_opens_and_no_longer_packs() {
        const YAML: &str = "package: { name: plan, display_name: Plan, description: Reads., version: 1.0.0, engine: ^2.0 }\nmodules: { main: main.ts }\nimports: [aomi/aave@^1]\n";
        let files = [(MANIFEST, YAML), ("main.ts", "export const a = 1;")];
        let members = files.map(|(path, text)| (path.to_owned(), text.as_bytes().to_vec()));
        let bytes = encode(&BTreeMap::from(members)).unwrap();
        let bundle = Bundle::open(bytes.clone(), &Uncovered).unwrap();
        assert_eq!(bundle.digest(), sha256(&bytes));
        let row = &bundle.manifest().json;
        assert_eq!(row["modules"], json!({ "main": "main.ts" }));
        assert_eq!(row["imports"], json!({ "aomi/aave": "^1" }));
        assert_eq!(PackageManifest::stored(row).unwrap().json, *row);

        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            std::fs::write(dir.path().join(path), text).unwrap();
        }
        let refused = Bundle::pack(dir.path(), None, &Uncovered, &BuiltBy::spec());
        let message = refused.err().unwrap().message;
        assert!(
            message.contains("TypeScript belongs in a workflow"),
            "{message}"
        );
    }

    /// RV19 F14: an asset that is also an address-only entry's optional
    /// interface is still required.
    #[test]
    fn a_missing_asset_is_refused() {
        let folder = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/aave"));
        let mut members = Bundle::pack(folder, None, &EvaluatorIds, &BuiltBy::spec())
            .unwrap()
            .members;
        let yaml = String::from_utf8(members[MANIFEST].clone()).unwrap().replace(
            "contracts:\n",
            "contracts:\n  spare:\n    addresses: { base: \"0x4444444444444444444444444444444444444444\" }\n",
        );
        for key in ["guards", "icon"] {
            let yaml = yaml.replace(
                "  engine: ",
                &format!("  {key}: abi/spare.json\n  engine: "),
            );
            members.insert(MANIFEST.to_owned(), yaml.into_bytes());
            let refused = Bundle::open(encode(&members).unwrap(), &EvaluatorIds)
                .err()
                .unwrap();
            assert_eq!(refused.message, "abi/spare.json is not in the bundle");
        }
    }

    /// `Vec<serde_json::Value>` gives `items: true`: registration refuses it,
    /// so publish does too.
    #[test]
    fn a_schema_no_provider_takes_is_refused() {
        let schema =
            r#"{"type":"object","properties":{"arguments":{"type":"array","items":true}}}"#;
        let Err(rejection) = Tool::new(&def(schema)) else {
            panic!("accepted");
        };
        assert_eq!(rejection.code, RejectionCode::ToolsInvalid);
        assert!(
            rejection.message.contains("arguments.items"),
            "{}",
            rejection.message
        );

        let schema = r#"{"type":"object","properties":{"arguments":{"type":"array","items":{"type":"string"}}}}"#;
        assert!(Tool::new(&def(schema)).is_ok());
    }

    /// The output schema is stored beside the argument schema, never in it, and
    /// a component without one stores and reads back as it always did.
    #[test]
    fn a_tool_stores_its_output_schema_apart_from_its_arguments() {
        let arguments = r#"{"type":"object","properties":{"id":{"type":"string"}}"#;
        let legacy = Tool::new(&def(&format!("{arguments}}}"))).unwrap();
        assert_eq!(legacy.output_schema, None);
        let row = serde_json::to_value(&legacy).unwrap();
        assert!(row.get("output_schema").is_none());
        assert_eq!(serde_json::from_value::<Tool>(row).unwrap(), legacy);

        let with =
            |output: &str| Tool::new(&def(&format!(r#"{arguments},"x-aomi-output":{output}}}"#)));
        let output = json!({
            "$ref": "#/$defs/Order",
            "$defs": { "Order": { "type": "object", "properties": { "raw": true } } },
        });
        let tool = with(&output.to_string()).unwrap();
        assert_eq!(tool.output_schema, Some(output));
        assert_eq!(tool.schema, legacy.schema);
        assert_eq!(tool.parameters(), legacy.parameters());
        let row = serde_json::to_value(&tool).unwrap();
        assert_eq!(serde_json::from_value::<Tool>(row).unwrap(), tool);

        for refused in [
            "null",
            "{}",
            r#"{"type":"object","additionalProperties":true}"#,
            // Untyped below the root is fine; an invalid schema is not.
            r##"{"type":"object","properties":{"a":{"$ref":"#/$defs/Gone"}}}"##,
            r#"{"type":"object","properties":{"a":{"$ref":"https://example.com/a.json"}}}"#,
            r#"{"type":"object","properties":{"a":{"$ref":"file:///etc/hostname"}}}"#,
            r#"{"type":"object","properties":{"a":{"type":"text"}}}"#,
        ] {
            let rejection = with(refused).err().unwrap_or_else(|| panic!("{refused}"));
            assert_eq!(rejection.code, RejectionCode::ToolsInvalid);
            assert!(
                rejection
                    .message
                    .starts_with("tool swap schema: the output schema"),
                "{}",
                rejection.message
            );
        }
    }

    /// The runtime reads the manifest and metadata from the row, as the
    /// bundle has them.
    #[test]
    fn the_row_keeps_the_manifest_and_metadata() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/aave");
        let bundle =
            Bundle::pack(Path::new(folder), None, &EvaluatorIds, &BuiltBy::spec()).unwrap();
        let stored = PackageManifest::stored(&bundle.manifest().json).unwrap();
        assert_eq!(stored.json, bundle.manifest().json);
        assert_eq!(stored.skills, bundle.manifest().skills);
        assert_eq!(stored.description, bundle.manifest().description);
        let metadata = Metadata::stored(&json!(bundle.metadata())).unwrap();
        assert_eq!(metadata.descriptor.as_ref(), bundle.descriptor());
        assert_eq!(metadata.skills.len(), bundle.manifest().skills.len());
    }

    #[test]
    fn release_projection_includes_only_described_tool_fields() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/aave");
        let bundle =
            Bundle::pack(Path::new(folder), None, &EvaluatorIds, &BuiltBy::spec()).unwrap();
        let mut tool = Tool::new(&def(r#"{"type":"object","properties":{}}"#)).unwrap();
        tool.writes = Some(false);
        tool.icon = Some("icon.svg".into());
        let stored = bundle.release_manifest(&[tool]);
        assert_eq!(
            stored["tools"]["swap"],
            json!({"writes":false,"icon":"icon.svg"})
        );
        assert_eq!(bundle.release_manifest(&[]), bundle.manifest().json);
        assert_eq!(PackageManifest::stored(&stored).unwrap().json, stored);
    }

    /// Publish checks the schema the provider sees: the host's arguments
    /// beside the guest's own.
    #[test]
    fn the_provider_schema_carries_the_host_arguments() {
        let continuation = ToolDef {
            continuation: true,
            ..def(
                r#"{"type":"object","properties":{"transfer":{"type":"string"}},"required":["transfer"]}"#,
            )
        };
        let tool = Tool::new(&continuation).unwrap();
        let parameters = tool.parameters();
        let mut required: Vec<String> =
            serde_json::from_value(parameters["required"].clone()).unwrap();
        required.sort();
        assert_eq!(
            required,
            ["commit_id", "source_tx_id", "transfer", "wallet_id"]
        );
        assert_eq!(parameters["properties"]["source_tx_id"]["type"], "string");
        assert_eq!(tool_schema_provider_error(&parameters), None);
        assert_eq!(
            tool.schema["required"],
            json!(["transfer"]),
            "the guest's own"
        );
    }

    fn fixtures() -> &'static Path {
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../sandbox/tests/fixtures"
        ))
    }

    /// The hello-reader members with the `version` and `engine` lines
    /// replaced by `keys`, and `provenance.json` when given.
    fn hello_members(keys: &str, provenance: Option<&[u8]>) -> BTreeMap<String, Vec<u8>> {
        let yaml = std::fs::read_to_string(fixtures().join("hello_reader.aomi.yaml"))
            .unwrap()
            .replace("  version: 1.0.0\n  engine: ^2.0\n", keys);
        let mut members = BTreeMap::from([
            (MANIFEST.to_owned(), yaml.into_bytes()),
            (
                "icon.svg".to_owned(),
                std::fs::read(fixtures().join("icon.svg")).unwrap(),
            ),
            (
                COMPONENT.to_owned(),
                std::fs::read(fixtures().join("hello_reader.wasm")).unwrap(),
            ),
        ]);
        if let Some(provenance) = provenance {
            members.insert(PROVENANCE.to_owned(), provenance.to_vec());
        }
        members
    }

    /// The members of `bytes` written into a fresh folder.
    fn unpacked(bytes: &[u8]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, data) in read_tar(bytes, false).unwrap() {
            if path != PROVENANCE {
                std::fs::write(dir.path().join(path), data).unwrap();
            }
        }
        dir
    }

    /// One cut: a bundle or folder with only a 1.x `aomi.toml` is refused,
    /// naming the converter; a manifest without `version` is refused.
    #[test]
    fn a_1x_manifest_is_refused_naming_the_converter() {
        let mut members = hello_members("  version: 1.0.0\n  engine: ^2.0\n", None);
        let yaml = members.remove(MANIFEST).unwrap();
        members.insert("aomi.toml".into(), yaml);
        let refused = Bundle::open(encode(&members).unwrap(), &EvaluatorIds)
            .err()
            .unwrap();
        assert_eq!(refused.code, RejectionCode::ManifestInvalid);
        assert!(
            refused.message.contains("aomi-build-core migrate"),
            "{}",
            refused.message
        );
        let dir = unpacked(&encode(&members).unwrap());
        let refused = Bundle::pack(dir.path(), None, &EvaluatorIds, &BuiltBy::spec())
            .err()
            .unwrap();
        assert!(
            refused.message.contains("aomi-build-core migrate"),
            "{}",
            refused.message
        );
        let refused = PackageManifest::parse(
            &String::from_utf8(hello_members("  engine: ^2.0\n", None)[MANIFEST].clone()).unwrap(),
        )
        .err()
        .unwrap();
        assert_eq!(
            refused.message,
            "aomi.yaml: package: missing field `version`"
        );
    }

    /// What `[package]` reads: the refusals of VERSIONING.md §7.
    #[test]
    fn version_and_engine_are_read_with_their_own_refusals() {
        let refused = |keys: &str| {
            let yaml = String::from_utf8(hello_members(keys, None)[MANIFEST].clone()).unwrap();
            let refused = PackageManifest::parse(&yaml).err().unwrap();
            (refused.code, refused.message)
        };
        let ok = |keys: &str| {
            let yaml = String::from_utf8(hello_members(keys, None)[MANIFEST].clone()).unwrap();
            PackageManifest::parse(&yaml).unwrap()
        };
        let beta = ok("  version: 1.4.0-beta.1\n  engine: ^2.0\n");
        assert_eq!(
            beta.version,
            Some(semver::Version::parse("1.4.0-beta.1").unwrap())
        );
        assert_eq!(beta.old_engine_key, None);
        let bare = ok("  version: \" 2.0.0 \"\n  engine: \"2.0\"\n");
        assert_eq!(bare.engine, semver::VersionReq::parse("^2.0").unwrap());
        assert_eq!(bare.engine_text, "2.0");
        assert_eq!(
            refused("  version: \"1.4\"\n  engine: ^2.0\n"),
            (
                RejectionCode::VersionInvalid,
                "[package] version \"1.4\" is not a semver version such as \"1.4.0\"".into()
            )
        );
        assert_eq!(
            refused("  version: 1.4.0+abc\n  engine: ^2.0\n"),
            (
                RejectionCode::VersionInvalid,
                "[package] version \"1.4.0+abc\": build metadata (+…) is not allowed".into()
            )
        );
        assert_eq!(
            refused("  version: 1.0.0\n"),
            (
                RejectionCode::ManifestInvalid,
                "aomi.yaml: package: missing field `engine`".into()
            )
        );
        assert_eq!(
            refused("  version: 1.0.0\n  engine: latest\n"),
            (
                RejectionCode::EngineInvalid,
                "[package] engine \"latest\" is not a version range such as \"^1.0\"".into()
            )
        );
        for key in ["world", "contract"] {
            assert_eq!(
                refused(&format!("  version: 1.0.0\n  engine: ^2.0\n  {key}: 1\n")),
                (
                    RejectionCode::ManifestInvalid,
                    format!("aomi.yaml: package.{key}: unknown key")
                )
            );
        }
    }

    /// The packed provenance: canonical, the same bytes (and digest) on
    /// every pack, naming what the component imports.
    #[test]
    fn packing_writes_provenance() {
        let bytes = encode(&hello_members("  version: 1.0.0\n  engine: ^2.0\n", None)).unwrap();
        let dir = unpacked(&bytes);
        let built_by = BuiltBy {
            build_core: "8.0.0".into(),
            build_core_rev: Some("abc123".into()),
        };
        let first = Bundle::pack(dir.path(), None, &EvaluatorIds, &built_by).unwrap();
        // A folder file of that name is not packed: it is generated.
        std::fs::write(dir.path().join(PROVENANCE), b"{}").unwrap();
        let second = Bundle::pack(dir.path(), None, &EvaluatorIds, &built_by).unwrap();
        assert_eq!(first.digest(), second.digest());
        let provenance = first.provenance().unwrap();
        assert_eq!(
            provenance,
            &Provenance {
                bundle_format: crate::BUNDLE_FORMAT,
                build_core: "8.0.0".into(),
                build_core_rev: Some("abc123".into()),
                sdk: Some("8.2.0".into()),
                interfaces: vec![
                    "aomi:package/trace@2.0.0".into(),
                    "aomi:package/types@2.0.0".into(),
                ],
            }
        );
        let member = first.member(PROVENANCE).unwrap();
        assert_eq!(
            std::str::from_utf8(member).unwrap(),
            r#"{"build_core":"8.0.0","build_core_rev":"abc123","bundle_format":1,"interfaces":["aomi:package/trace@2.0.0","aomi:package/types@2.0.0"],"sdk":"8.2.0"}"#
        );

        // An engine the component's imports fall outside is refused at pack.
        let narrow = encode(&hello_members("  version: 1.0.0\n  engine: ^2.1\n", None)).unwrap();
        let refused = Bundle::pack(unpacked(&narrow).path(), None, &EvaluatorIds, &built_by)
            .err()
            .unwrap();
        assert_eq!(refused.code, RejectionCode::EngineMismatch);
        let next = encode(&hello_members("  version: 1.0.0\n  engine: ^3.0\n", None)).unwrap();
        let refused = Bundle::pack(unpacked(&next).path(), None, &EvaluatorIds, &built_by)
            .err()
            .unwrap();
        assert_eq!(refused.code, RejectionCode::EngineUnsupported);
        // ...and a stored bundle saying so does not open.
        let refused = Bundle::open(next, &EvaluatorIds).err().unwrap();
        assert_eq!(
            (refused.code, refused.message.as_str()),
            (
                RejectionCode::EngineUnsupported,
                "engine ^3.0: this host serves aomi:package 2.4.0"
            )
        );
    }

    /// Publish holds `provenance.json` to the component it ships with.
    #[tokio::test]
    async fn the_release_check_holds_provenance_to_the_component() {
        let keys = "  version: 1.4.0\n  engine: ^2.0\n";
        let sandbox = Sandbox::new().unwrap();
        let check = |provenance: Option<Vec<u8>>| {
            let bytes = encode(&hello_members(keys, provenance.as_deref())).unwrap();
            let sandbox = &sandbox;
            async move {
                let bundle = Bundle::open(bytes, &EvaluatorIds)?;
                bundle
                    .check(sandbox, "local", &TokenRegistry::default())
                    .await
                    .map(|c| c.release)
            }
        };
        let good = Provenance {
            bundle_format: 1,
            build_core: "8.0.0".into(),
            build_core_rev: None,
            sdk: Some("8.2.0".into()),
            interfaces: vec![
                "aomi:package/trace@2.0.0".into(),
                "aomi:package/types@2.0.0".into(),
            ],
        };
        let release = check(Some(good.bytes())).await.unwrap();
        assert_eq!(
            (release.version.as_str(), release.engine.as_str()),
            ("1.4.0", "^2.0")
        );
        assert_eq!(release.provenance, good);
        assert_eq!(release.contract, 2);

        let refused = check(None).await.err().unwrap();
        assert_eq!(
            (refused.code, refused.message.as_str()),
            (
                RejectionCode::ProvenanceInvalid,
                "the bundle has no provenance.json; pack it with aomi-build-core 8 or later"
            )
        );
        let claims = Provenance {
            interfaces: vec![
                "aomi:package/chain@2.0.0".into(),
                "aomi:package/types@2.0.0".into(),
            ],
            ..good.clone()
        };
        let refused = check(Some(claims.bytes())).await.err().unwrap();
        assert_eq!(
            (refused.code, refused.message.as_str()),
            (
                RejectionCode::ProvenanceInvalid,
                "provenance.json lists aomi:package/chain@2.0.0, aomi:package/types@2.0.0; the component imports aomi:package/trace@2.0.0, aomi:package/types@2.0.0"
            )
        );
        let sdk = Provenance {
            sdk: None,
            ..good.clone()
        };
        let refused = check(Some(sdk.bytes())).await.err().unwrap();
        assert_eq!(
            refused.message,
            "provenance.json lists no SDK version; the component carries SDK 8.2.0"
        );
        // Not canonical, or not the struct: refused when opened.
        let pretty = serde_json::to_vec_pretty(&good).unwrap();
        let refused = check(Some(pretty)).await.err().unwrap();
        assert_eq!(
            (refused.code, refused.message.as_str()),
            (
                RejectionCode::ProvenanceInvalid,
                "provenance.json is not canonical JSON; pack it again"
            )
        );
        let refused = check(Some(br#"{"extra":1}"#.to_vec())).await.err().unwrap();
        assert_eq!(refused.code, RejectionCode::ProvenanceInvalid);
        assert!(
            refused.message.starts_with("provenance.json: "),
            "{}",
            refused.message
        );
    }
}
