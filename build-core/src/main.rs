//! `aomi-build-core`: the hidden binary behind `aomi build` (D13). It knows
//! what a package is from `aomi-spec`, the crate the server judges packages
//! with. `check` and `pack` run the Manager's publish validation and canonical
//! re-pack (the checks that need Aomi's built-in guard rows run at publish); `manifest` reads a
//! package's name, or a project's packages and agents, without packing.
//! `init`, `new` and `tool add` write the files an author starts from;
//! `onchain add` writes an ABI or IDL into a package; `gen` writes what its
//! code reads of its release. `doctor` checks a project locally. `test`
//! runs a package's fixture cases on its component in the sandbox.
//!
//! Every command prints one JSON object on stdout. A refusal prints
//! `{"error":{"code","message"}}` and exits 1; so does a `test` report with
//! failed cases, whose object then holds both the report and the `error`.

mod contracts;
mod doctor;
mod fixtures;
mod generate;
mod legs;
mod scaffold;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use aomi_sandbox::Sandbox;
use aomi_spec::{
    BuiltBy, Bundle, EvaluatorIds, PackageManifest, Release, ReleaseRejection, RootManifest,
    TokenRegistry,
};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};

use crate::contracts::Interface;

#[derive(Parser)]
#[command(name = "aomi-build-core", version)]
enum Command {
    /// Validate a package as publish does. Takes a package folder, which is
    /// packed first, or a bundle file, such as an existing release. Its
    /// guard ids name the publisher `local`. A folder keeps the release in
    /// `.aomi-release.json`, which a backend's `--packages-dir` runs it from.
    /// `untitled` lists the tools, writes and skill-named reads without a
    /// title; `coverage` is the same as one line to print (`all titled` or
    /// `no title: ...`). A package with `[onchain]` token entries needs
    /// `--tokens`: they are held against that `aomi/tokens` folder or bundle,
    /// as publish holds them against the live registry (and the SDK's native
    /// coins). `aomi build` fetches the registry from the Build API.
    Check {
        path: PathBuf,
        /// The built component, in place of the folder's `package.wasm`.
        #[arg(long)]
        wasm: Option<PathBuf>,
        /// The `aomi/tokens` package (folder or bundle) to check token
        /// entries against; required when the package has any.
        #[arg(long)]
        tokens: Option<PathBuf>,
    },
    /// Run every fixture case (`fixtures/<case>.json`) of a package folder
    /// on its component in the sandbox, against the recorded HTTP, chain
    /// and simulation replies, after packing and checking it as `check`
    /// does (token entries need `--tokens` here too). Staged transactions
    /// are checked against the package's own `[onchain]` rows.
    Test {
        folder: PathBuf,
        /// The built component, in place of the folder's `package.wasm`.
        #[arg(long)]
        wasm: Option<PathBuf>,
        /// Only this case (a file stem); repeat for more.
        #[arg(long = "case")]
        cases: Vec<String>,
        /// As `check --tokens`: required when the package has token entries.
        #[arg(long)]
        tokens: Option<PathBuf>,
    },
    /// Read a package folder's `[package] name`, and nothing else of its
    /// `aomi.toml`: `pack` checks the rest. On a project root: the
    /// publisher, each package's path and name (or why it has none) and
    /// each agent's name and voice.
    Manifest { folder: PathBuf },
    /// Start a project in `dir`: its root `aomi.toml`, the schema copy its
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
    /// Write `generated/descriptor.json` and `generated/onchain.ts` from a
    /// package's `[onchain]` sections.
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
    Onchain(Onchain),
    /// Check a project (root `aomi.toml`) or one package folder locally.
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
    /// An agent in the root `aomi.toml` with every package it lists.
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
enum Onchain {
    /// Add an ABI (EVM) or IDL (Solana) to a package, as `abi/<label>.json`
    /// or `idl/<label>.json`, with an `[onchain.<label>]` entry.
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
            Self::Check { path, wasm, tokens } => {
                let bundle = open(&path, wasm.as_deref())?;
                let registry = token_registry(tokens.as_deref(), &bundle)?;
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
                let checked = bundle.check(&sandbox, "local", &registry).await?;
                if path.is_dir() {
                    let json = serde_json::to_vec(&checked.release)
                        .map_err(|e| Refusal::new("io", e.to_string()))?;
                    prepare(&path, &json)?;
                }
                // What a person would see untitled: warnings, not refusals.
                let untitled = bundle.untitled(&checked.release.tools);
                let coverage = coverage(&untitled);
                Ok(
                    json!({ "release": checked.release, "untitled": untitled, "coverage": coverage }),
                )
            }
            Self::Test {
                folder,
                wasm,
                cases,
                tokens,
            } => fixtures::run(&folder, wasm.as_deref(), &cases, tokens.as_deref()).await,
            Self::Manifest { folder } => {
                let path = folder.join("aomi.toml");
                let text = std::fs::read_to_string(&path).map_err(|e| Refusal::io(&path, e))?;
                if !is_root(&text) {
                    return Ok(json!({ "package": PackageManifest::name(&text)? }));
                }
                let root = RootManifest::parse(&text)?;
                let packages = root.packages.iter().map(|p| {
                    let path = folder.join(&p.path).join("aomi.toml");
                    let named = std::fs::read_to_string(&path)
                        .map_err(|e| Refusal::io(&path, e))
                        .and_then(|text| Ok(PackageManifest::name(&text)?));
                    match named {
                        Ok(name) => json!({ "path": p.path, "package": name }),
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
                let bundle = pack(&folder, wasm.as_deref())?;
                std::fs::write(&out, bundle.bytes()).map_err(|e| Refusal::io(&out, e))?;
                let manifest = bundle.manifest();
                Ok(json!({
                    "package": manifest.config.package.name,
                    "version": manifest.version.as_ref().map(ToString::to_string),
                    "engine": manifest.engine_text,
                    "digest": bundle.digest(),
                    "size": bundle.bytes().len(),
                    "provenance": bundle.provenance(),
                    "out": out,
                }))
            }
            Self::Onchain(Onchain::Add {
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

/// A package folder, packed first, or a bundle file.
fn open(path: &Path, wasm: Option<&Path>) -> Result<Bundle, Refusal> {
    Ok(match path.is_dir() {
        true => pack(path, wasm)?,
        false => Bundle::from_tar(&read(path)?, &EvaluatorIds)?,
    })
}

/// Whether `folder` holds a Rust crate: a `Cargo.toml` with a `[package]`
/// table, or Cargo's legacy `[project]` alias for it. A virtual workspace
/// manifest defines no crate.
pub(crate) fn is_crate(folder: &Path) -> bool {
    std::fs::read_to_string(folder.join("Cargo.toml"))
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .is_some_and(|manifest| {
            manifest.contains_key("package") || manifest.contains_key("project")
        })
}

/// Packs the package at `folder` with its component: `wasm`, else
/// `folder/package.wasm`. A Rust package (a crate `Cargo.toml`) with neither
/// is refused: packed text-only, it would list none of its tools, and
/// `check` would read every one of them titled.
pub(crate) fn pack(folder: &Path, wasm: Option<&Path>) -> Result<Bundle, Refusal> {
    if wasm.is_none() && is_crate(folder) && !folder.join("package.wasm").exists() {
        return Err(Refusal::new(
            "component_missing",
            format!(
                "{} is a Rust package (Cargo.toml) with no component: build it with \
                 `aomi build pack`, or pass --wasm <component>",
                folder.display()
            ),
        ));
    }
    Ok(Bundle::pack(folder, wasm, &EvaluatorIds, &built_by())?)
}

/// What `bundle`'s token entries are held against: the `aomi/tokens`
/// folder or bundle at `tokens`. Without one, a bundle with token entries
/// is refused (they are checked, never skipped) and any other gets the
/// empty registry. `check` and `test` both read `--tokens` here.
pub(crate) fn token_registry(
    tokens: Option<&Path>,
    bundle: &Bundle,
) -> Result<TokenRegistry, Refusal> {
    let invalid = |message: String| Refusal::new("manifest_invalid", message);
    match tokens {
        Some(tokens) => {
            let registry = open(tokens, None)?;
            let descriptor = (registry.descriptor())
                .ok_or_else(|| invalid(format!("{} has no [onchain] tokens", tokens.display())))?;
            let registry = TokenRegistry::of(descriptor).map_err(invalid)?;
            if registry.is_empty() {
                return Err(invalid(format!(
                    "{} has no token deployments: --tokens names the aomi/tokens registry",
                    tokens.display()
                )));
            }
            Ok(registry)
        }
        None if (bundle.descriptor().into_iter())
            .flat_map(|d| d.contracts.values())
            .any(|d| d.token.is_some()) =>
        {
            Err(invalid(
                "[onchain] token entries are checked against the aomi/tokens registry, \
                 and none was given: `aomi build` fetches it from the Build API; \
                 offline, pass --tokens <aomi/tokens folder or bundle file>"
                    .to_owned(),
            ))
        }
        None => Ok(TokenRegistry::default()),
    }
}

/// `check`'s `untitled` as one line for a person: `doctor`'s wording.
fn coverage(untitled: &[String]) -> String {
    match untitled {
        [] => "all titled".to_owned(),
        _ => format!("no title: {}", untitled.join(", ")),
    }
}

/// Whether an `aomi.toml` is a project root: it has `[project]`.
fn is_root(text: &str) -> bool {
    text.parse::<toml::Table>()
        .is_ok_and(|t| t.contains_key("project"))
}

/// A package folder packed without building it: a package with code and
/// no `package.wasm` packs as if text-only, which checks every member but
/// the component.
fn pack_unbuilt(folder: &Path) -> Result<Bundle, ReleaseRejection> {
    Bundle::pack(folder, None, &EvaluatorIds, &built_by())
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
