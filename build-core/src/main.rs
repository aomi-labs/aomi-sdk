//! `aomi-build-core`: the hidden binary behind `aomi build` (D13). It knows
//! what a package is from `aomi-spec`, the crate the server judges packages
//! with. `check` and `pack` run the Manager's publish validation and canonical
//! re-pack (the checks that need Aomi's built-in guard rows run at publish); `manifest` reads a
//! package's name, or a project's packages and agents, without packing.
//! `init`, `new` and `tool add` write the files an author starts from;
//! `contracts add` writes an ABI or IDL into a package; `gen` writes what its
//! code reads of its release. `doctor` checks a project locally. `test`
//! runs a package's fixture cases on its component in the sandbox; `record`
//! writes one from a live call.
//!
//! Every command prints one JSON object on stdout. A refusal prints
//! `{"error":{"code","message"}}` and exits 1; so does a `test` report with
//! failed cases, whose object then holds both the report and the `error`.

mod compile;
mod contracts;
mod doctor;
mod draft;
mod fixtures;
mod generate;
mod legs;
mod migrate;
mod pipeline;
mod record;
mod scaffold;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use aomi_sandbox::Sandbox;
use aomi_spec::{
    BuiltBy, Bundle, LocalCatalogue, PackageManifest, Release, ReleaseRejection, RootManifest,
};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};

use crate::contracts::Interface;

#[derive(Parser)]
#[command(name = "aomi-build-core", version)]
enum Command {
    /// Build and validate one package, running fixtures before saving the bundle.
    Build(pipeline::Build),
    /// Validate a package as publish does. Takes a package folder, which is
    /// packed first, or a bundle file, such as an existing release. Its
    /// guard ids name the publisher `local`. A folder keeps the release in
    /// `.aomi-release.json`, which a backend's `--packages-dir` runs it from.
    Check {
        path: PathBuf,
        /// The built component, in place of the folder's `package.wasm`.
        #[arg(long)]
        wasm: Option<PathBuf>,
        /// Packed aomi/tokens bundle for checking token definitions and references.
        #[arg(long)]
        registry: Option<PathBuf>,
    },
    /// Run every fixture case (`fixtures/<case>.json`) of a package folder
    /// on its component in the sandbox, against the recorded HTTP, chain
    /// and simulation replies, after packing and checking it as `check`
    /// does. Staged transactions are checked against the package's own
    /// `[contracts]` rows.
    Test {
        folder: PathBuf,
        /// The built component, in place of the folder's `package.wasm`.
        #[arg(long)]
        wasm: Option<PathBuf>,
        /// Only this case (a file stem); repeat for more.
        #[arg(long = "case")]
        cases: Vec<String>,
    },
    /// Run one tool call against live HTTP and RPC and write it as a new
    /// fixture case, which `test` then replays.
    Record(record::Record),
    /// Read a package folder's `package.name`, and nothing else of its
    /// `aomi.yaml`: `pack` checks the rest. On a project root: the
    /// publisher, each package's path, name and need for contract codegen
    /// (or why it could not be read), and each agent's name and voice.
    Manifest { folder: PathBuf },
    /// Start a project in `dir`: its root `aomi.yaml`, the schema copy its
    /// packages point to, and its first package.
    Init {
        #[arg(default_value = ".")]
        dir: PathBuf,
        #[arg(long)]
        publisher: String,
        /// The first package's name; the folder's name by default.
        #[arg(long)]
        name: Option<String>,
    },
    #[command(subcommand)]
    New(New),
    #[command(subcommand)]
    Tool(ToolCommand),
    /// Write `generated/descriptor.json` and `generated/contracts.ts` from a
    /// package's `[contracts]` sections.
    Gen {
        #[arg(default_value = ".")]
        package: PathBuf,
    },
    /// Write the canonical bundle of a package folder.
    Pack {
        folder: PathBuf,
        #[arg(long)]
        wasm: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
    },
    #[command(subcommand)]
    Contracts(Contracts),
    /// Convert a 1.x package folder to 2.0: `aomi.toml` (and the
    /// `onchain.toml` it names) to `aomi.yaml`, `onchain!()`/`contracts!()`
    /// lines out, `[tools.<name>]` into each Tool's `WRITES` and `ICON`.
    /// Prints whether the compiled descriptor is byte-identical before and after.
    Migrate {
        folder: PathBuf,
        /// Write the converted package here (a copy) instead of in place.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Check a project (root `aomi.yaml` with `project:`) or one package folder locally.
    Doctor {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Subcommand)]
enum New {
    /// A text-only package at `packages/<name>`, listed in the root.
    Package {
        name: String,
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    /// An agent in the root `aomi.yaml` with every package it lists.
    Agent {
        name: String,
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
}

#[derive(Subcommand)]
enum ToolCommand {
    /// A tool stub in the package's `src/lib.rs`.
    Add {
        name: String,
        #[arg(long, default_value = ".")]
        package: PathBuf,
    },
}

#[derive(Subcommand)]
enum Contracts {
    /// Add an ABI (EVM) or IDL (Solana) to a package, as `abi/<label>.json`
    /// or `idl/<label>.json`, with a `[contracts.<label>]` entry.
    #[command(group = clap::ArgGroup::new("source").required(true))]
    Add {
        label: String,
        /// An ABI or IDL JSON file.
        #[arg(long, group = "source")]
        file: Option<PathBuf>,
        /// Aomi's contract lookup answer (`evm_get_contract` or
        /// `svm_get_program`), naming exactly one contract or program.
        #[arg(long, group = "source")]
        lookup: Option<PathBuf>,
        /// A deployment, `<chain>=<address>`; repeat for more chains.
        #[arg(long, value_parser = deployment)]
        address: Vec<(String, String)>,
        #[arg(long, default_value = ".")]
        package: PathBuf,
    },
}

/// Why a command failed: a release rejection code, or one of this binary's.
#[derive(Debug)]
pub struct Refusal {
    code: &'static str,
    message: String,
}

impl Refusal {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn io(path: &Path, error: std::io::Error) -> Self {
        Self::new("io", format!("{}: {error}", path.display()))
    }
}

impl From<ReleaseRejection> for Refusal {
    fn from(rejection: ReleaseRejection) -> Self {
        Self::new(rejection.code.as_str(), rejection.message)
    }
}

impl Command {
    async fn run(self) -> Result<Value, Refusal> {
        match self {
            Self::Build(build) => Ok(build.run().await),
            Self::Check {
                path,
                wasm,
                registry,
            } => {
                let bundle = if path.is_dir() {
                    Bundle::pack(&path, wasm.as_deref(), &LocalCatalogue, &built_by())?
                } else {
                    Bundle::from_tar(&read(&path)?, &LocalCatalogue)?
                };
                let mut inputs = bundle
                    .manifest()
                    .members()
                    .into_iter()
                    .map(|m| path.join(m));
                if path.is_dir()
                    && (inputs.any(|input| prepared(&path, &input))
                        || wasm.as_deref().is_some_and(|wasm| prepared(&path, wasm)))
                {
                    return Err(Refusal::new(
                        "manifest_invalid",
                        format!(
                            "{} is written by check; no input can be it",
                            Release::PREPARED
                        ),
                    ));
                }
                let sandbox = Sandbox::new().map_err(|e| Refusal::new("sandbox", e.to_string()))?;
                let tokens = match registry {
                    Some(path) => token_registry(&path)?,
                    None => aomi_spec::TokenRegistry::default(),
                };
                let checked = bundle.check(&sandbox, "local", &tokens).await?;
                if path.is_dir() {
                    let json = serde_json::to_vec(&checked.release)
                        .map_err(|e| Refusal::new("io", e.to_string()))?;
                    prepare(&path, &json)?;
                }
                Ok(json!({ "release": checked.release }))
            }
            Self::Test {
                folder,
                wasm,
                cases,
            } => fixtures::run(&folder, wasm.as_deref(), &cases).await,
            Self::Record(record) => record.run().await,
            Self::Migrate { folder, out } => migrate::run(&folder, out.as_deref()),
            Self::Manifest { folder } => {
                let (kind, text) = read_manifest(&folder)?;
                if kind == aomi_spec::Kind::Package {
                    return Ok(json!({ "package": PackageManifest::head(&text)?.name }));
                }
                let root = RootManifest::parse(&text)?;
                let packages = root.packages.iter().map(|p| {
                    let path = folder.join(&p.path).join("aomi.yaml");
                    let named = std::fs::read_to_string(&path)
                        .map_err(|e| Refusal::io(&path, e))
                        .and_then(|text| Ok(PackageManifest::head(&text)?));
                    match named {
                        Ok(head) => {
                            json!({ "path": p.path, "package": head.name, "contracts": head.contracts })
                        }
                        Err(r) => {
                            json!({ "path": p.path, "error": format!("{}: {}", r.code, r.message) })
                        }
                    }
                });
                let agents = root
                    .agents
                    .iter()
                    .map(|a| json!({ "name": a.name, "voice": a.voice }));
                Ok(json!({
                    "publisher": root.project.publisher,
                    "packages": packages.collect::<Vec<_>>(),
                    "agents": agents.collect::<Vec<_>>(),
                }))
            }
            Self::Init {
                dir,
                publisher,
                name,
            } => scaffold::init(&dir, &publisher, name),
            Self::New(New::Package { name, root }) => scaffold::new_package(&root, &name),
            Self::New(New::Agent { name, root }) => scaffold::new_agent(&root, &name),
            Self::Tool(ToolCommand::Add { name, package }) => scaffold::tool_add(&package, &name),
            Self::Gen { package } => generate::run(&package),
            Self::Pack { folder, wasm, out } => {
                let bundle = Bundle::pack(&folder, wasm.as_deref(), &LocalCatalogue, &built_by())?;
                std::fs::write(&out, bundle.bytes()).map_err(|e| Refusal::io(&out, e))?;
                Ok(pipeline::packed(&bundle, &out))
            }
            Self::Contracts(Contracts::Add {
                label,
                file,
                lookup,
                address,
                package,
            }) => {
                let (interface, found) = match (file, lookup) {
                    (Some(file), _) => (Interface::file(read_json(&file)?)?, None),
                    (None, Some(lookup)) => Interface::lookup(read_json(&lookup)?)?,
                    (None, None) => unreachable!("clap requires a source"),
                };
                interface.add(&package, &label, found.into_iter().chain(address).collect())
            }
            Self::Doctor { path } => Ok(doctor::run(&path)),
        }
    }
}

/// What a folder or bundle with only a 1.x `aomi.toml` is told.
pub(crate) const MIGRATE: &str = "aomi.toml is the 1.x manifest; convert the project or package with `aomi-build-core migrate <dir>` (aomi build migrate)";

/// A folder's `aomi.yaml` and what it is (`project:` or `package:`); an
/// `aomi.toml` there instead is refused, naming the converter.
pub(crate) fn read_manifest(folder: &Path) -> Result<(aomi_spec::Kind, String), Refusal> {
    let path = folder.join("aomi.yaml");
    if !path.is_file() && folder.join("aomi.toml").is_file() {
        return Err(Refusal::new("manifest_invalid", MIGRATE));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| Refusal::io(&path, e))?;
    let kind = aomi_spec::kind_of(&text)
        .map_err(|e| Refusal::new("manifest_invalid", format!("aomi.yaml: {e}")))?;
    Ok((kind, text))
}

/// Whether a 1.x `aomi.toml` is a project root: it has `[project]`.
pub(crate) fn is_root(text: &str) -> bool {
    text.parse::<toml::Table>()
        .is_ok_and(|t| t.contains_key("project"))
}

/// A package folder packed without building it: a package with code and
/// no `package.wasm` packs as if text-only, which checks every member but
/// the component.
fn pack_unbuilt(folder: &Path) -> Result<Bundle, ReleaseRejection> {
    Bundle::pack(folder, None, &LocalCatalogue, &built_by())
}

/// This binary, as the provenance of what it packs names it: its version
/// and, when built with `AOMI_BUILD_CORE_REV` set, the aomi-sdk revision.
pub(crate) fn built_by() -> BuiltBy {
    BuiltBy {
        build_core: env!("CARGO_PKG_VERSION").to_owned(),
        build_core_rev: option_env!("AOMI_BUILD_CORE_REV")
            .filter(|rev| !rev.is_empty())
            .map(str::to_owned),
    }
}

fn deployment(text: &str) -> Result<(String, String), String> {
    text.split_once('=')
        .map(|(chain, address)| (chain.to_owned(), address.to_owned()))
        .ok_or_else(|| format!("{text:?} is not <chain>=<address>"))
}

/// Whether `input` is `folder`'s prepared release, comparing paths
/// without case, as a case-insensitive volume does.
fn prepared(folder: &Path, input: &Path) -> bool {
    let key = |path: &Path| Some(path.canonicalize().ok()?.to_string_lossy().to_lowercase());
    let input = std::path::absolute(input).unwrap_or_default();
    let named = (input.file_name())
        .is_some_and(|name| (name.to_string_lossy()).eq_ignore_ascii_case(Release::PREPARED));
    named
        && input
            .parent()
            .and_then(key)
            .is_some_and(|dir| Some(dir) == key(folder))
}

/// Writes `folder`'s prepared release through a fresh file renamed over
/// it, so a link at that path is replaced, never followed. Only a fresh
/// file this call created is removed on failure.
fn prepare(folder: &Path, json: &[u8]) -> Result<(), Refusal> {
    use std::io::Write;
    let prepared = folder.join(Release::PREPARED);
    let fresh = folder.join(format!("{}.{}", Release::PREPARED, std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&fresh)
        .map_err(|e| Refusal::io(&fresh, e))?;
    let written = file
        .write_all(json)
        .and_then(|()| std::fs::rename(&fresh, &prepared));
    written.map_err(|e| {
        let _ = std::fs::remove_file(&fresh);
        Refusal::io(&prepared, e)
    })
}

fn token_registry(path: &Path) -> Result<aomi_spec::TokenRegistry, Refusal> {
    let bundle = Bundle::from_tar(&read(path)?, &LocalCatalogue)?;
    let invalid = || Refusal::new("manifest_invalid", "expected a nonempty tokens package");
    if bundle.manifest().config.package.name != "tokens" {
        return Err(invalid());
    }
    let tokens = aomi_spec::TokenRegistry::of(bundle.descriptor().ok_or_else(invalid)?)
        .map_err(|error| Refusal::new("manifest_invalid", error))?;
    if tokens.is_empty() {
        return Err(invalid());
    }
    Ok(tokens)
}

fn read(path: &Path) -> Result<Vec<u8>, Refusal> {
    std::fs::read(path).map_err(|e| Refusal::io(path, e))
}

fn read_json(path: &Path) -> Result<Value, Refusal> {
    serde_json::from_slice(&read(path)?)
        .map_err(|e| Refusal::new("interface_invalid", format!("{}: {e}", path.display())))
}

// One thread, as the sandbox's own tests run: on a busy machine a
// multi-threaded runtime intermittently surfaced a fixture's plain-HTTP
// exchange to the guest as `connection reset` (seen at load 130+, never on
// one thread).
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match Command::parse().run().await {
        // A report that carries an `error` (failed cases) fails the command.
        Ok(value) if value.get("error").is_some() => {
            println!("{value}");
            ExitCode::FAILURE
        }
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(refusal) => {
            println!(
                "{}",
                json!({ "error": { "code": refusal.code, "message": refusal.message } })
            );
            ExitCode::FAILURE
        }
    }
}
