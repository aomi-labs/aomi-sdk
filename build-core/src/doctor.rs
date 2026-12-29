//! `doctor`: the server's own checks on a project, run locally without
//! compiling anything, and the toolchain a package with tools needs.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use aomi_spec::vocabulary::canonical_chain;
use aomi_spec::{Approvals, Bundle, CHAINS, RootManifest, TokenEntry};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Level {
    Error,
    Warn,
}

#[derive(Serialize)]
struct Finding {
    level: Level,
    /// The root, an agent or a package path.
    subject: String,
    message: String,
}

#[derive(Default)]
struct Doctor {
    findings: Vec<Finding>,
    code: bool,
}

/// Checks `path`: a project root (`project:` in its `aomi.yaml`) with its
/// agents and packages, or one package folder (`package:`).
pub fn run(path: &Path) -> Value {
    let mut doctor = Doctor::default();
    match crate::read_manifest(path) {
        Err(e) => doctor.error(".", e.message),
        Ok((aomi_spec::Kind::Project, text)) => doctor.root(path, &text),
        Ok((aomi_spec::Kind::Package, _)) => doctor.package(path, "."),
    }
    if doctor.code {
        doctor.toolchain(path);
    }
    let ok = !doctor.findings.iter().any(|f| f.level == Level::Error);
    json!({ "ok": ok, "findings": doctor.findings })
}

impl Doctor {
    fn error(&mut self, subject: &str, message: String) {
        self.push(Level::Error, subject, message);
    }

    fn push(&mut self, level: Level, subject: &str, message: String) {
        self.findings.push(Finding {
            level,
            subject: subject.to_owned(),
            message,
        });
    }

    /// Old spellings an `[[agents]]` entry or `[package]` table still reads.
    fn old_spellings(&mut self, subject: &str, written: &toml::Value) {
        let chains = written.get("chains").and_then(toml::Value::as_array);
        for chain in chains.into_iter().flatten().filter_map(toml::Value::as_str) {
            let spelling = canonical_chain(chain);
            if chain != spelling {
                let message = format!("in chains, write {spelling:?} for {chain:?}");
                self.push(Level::Warn, subject, message);
            }
        }
        if written
            .get("wallet_rules")
            .and_then(|rules| rules.get("families"))
            .is_some()
        {
            let message =
                "remove wallet_rules.families; wallet families are derived from the agent's chains";
            self.push(Level::Warn, subject, message.into());
        }
    }

    fn root(&mut self, dir: &Path, text: &str) {
        let root = match RootManifest::parse(text) {
            Ok(root) => root,
            Err(e) => return self.error(".", e.to_string()),
        };
        // The agents as written, before they are read canonically.
        let written = aomi_spec::yaml::load(text).ok();
        let written: Vec<toml::Value> = (written.as_ref())
            .and_then(|node| node.get("agents"))
            .map(aomi_spec::yaml::Node::json)
            .and_then(|agents| toml::Value::try_from(json!({ "agents": agents })).ok())
            .and_then(|v| v.get("agents").and_then(toml::Value::as_array).cloned())
            .unwrap_or_default();
        for (agent, entry) in root.agents.iter().zip(&written) {
            self.old_spellings(&agent.name, entry);
        }
        for agent in &root.agents {
            let mut files = BTreeMap::new();
            if let Some(voice) = &agent.voice {
                match std::fs::read_to_string(dir.join(voice)) {
                    Ok(text) => _ = files.insert(voice.clone(), text),
                    Err(e) => self.error(&agent.name, format!("voice {voice}: {e}")),
                }
            }
            if let Err(e) = root.agent(&agent.name, &files, &CHAINS) {
                self.error(&agent.name, e.to_string());
            }
        }
        for package in &root.packages {
            self.package(&dir.join(&package.path), &package.path);
        }
    }

    /// The bundle checks without building the component, and whether
    /// `generated/` still matches the `[contracts]` sections.
    fn package(&mut self, folder: &Path, subject: &str) {
        self.code |= folder.join("Cargo.toml").is_file();
        match crate::pack_unbuilt(folder) {
            Err(e) => self.error(subject, e.to_string()),
            Ok(bundle) => {
                // The chains as written, before they are read canonically.
                let written = (bundle.member("aomi.yaml"))
                    .and_then(|text| std::str::from_utf8(text).ok())
                    .and_then(|text| aomi_spec::yaml::load(text).ok());
                let chains = (written.as_ref())
                    .and_then(|node| node.get("package")?.get("chains"))
                    .map(aomi_spec::yaml::Node::json);
                if let Some(Ok(chains)) =
                    chains.map(|chains| toml::Value::try_from(json!({ "chains": chains })))
                {
                    self.old_spellings(subject, &chains);
                }
                let manifest = bundle.manifest();
                if manifest.description.trim_start().starts_with("TODO:") {
                    self.push(
                        Level::Warn,
                        subject,
                        "Replace the TODO in package.description".into(),
                    );
                }
                for skill in &manifest.skills {
                    if skill.description.trim_start().starts_with("TODO:") {
                        self.push(
                            Level::Warn,
                            subject,
                            format!("Replace the TODO in the description of skill {}", skill.id),
                        );
                    }
                    if bundle
                        .member(&skill.path)
                        .and_then(|bytes| std::str::from_utf8(bytes).ok())
                        .is_some_and(|text| {
                            text.lines()
                                .any(|line| line.trim_start().starts_with("TODO:"))
                        })
                    {
                        self.push(
                            Level::Warn,
                            subject,
                            format!("Replace the TODO in {}", skill.path),
                        );
                    }
                }
                self.unfinished(subject, &bundle);
                let name = &manifest.config.package.name;
                if folder.file_name().is_some_and(|f| f != name.as_str()) {
                    let message = format!("the folder is not named after the package {name}");
                    self.push(Level::Warn, subject, message);
                }
                let generated = std::fs::read(folder.join(crate::generate::DESCRIPTOR)).ok();
                if generated.is_some_and(|g| bundle.member("descriptor.json") != Some(&g[..])) {
                    let message = format!(
                        "{} is stale: run aomi build gen",
                        crate::generate::DESCRIPTOR
                    );
                    self.push(Level::Warn, subject, message);
                }
            }
        }
    }

    /// What a person sees worse than it could be: a missing logo, contracts
    /// shown by address and tokens shown without their symbol. Also rules that
    /// look like protection and are none.
    fn unfinished(&mut self, subject: &str, bundle: &Bundle) {
        let manifest = bundle.manifest();
        if manifest.icon.is_none() {
            let message = "no icon, so people see this package without its logo; add a square, single-color SVG and write icon: icon.svg under package";
            self.push(Level::Warn, subject, message.into());
        }
        let Some(descriptor) = bundle.descriptor() else {
            return;
        };
        let spent: Vec<&String> = (descriptor.contracts.values())
            .filter_map(|d| match &d.approval_spender {
                Approvals::Tokens(tokens) => Some(&tokens.erc20),
                Approvals::Known(_) => None,
            })
            .flatten()
            .collect();
        let (mut contracts, mut unnamed) = (0, Vec::new());
        let (mut undeclared, mut wrappers) = (Vec::new(), Vec::new());
        let (mut unguarded, mut shared) = (Vec::new(), Vec::new());
        for (label, d) in &descriptor.contracts {
            let spends = !matches!(&d.approval_spender, Approvals::Known(false));
            if d.claim.is_some() && (spends || !d.writes.is_empty()) {
                unguarded.push(label.as_str());
            }
            // The release check knows which listed tokens Aomi checks itself.
            if matches!(&d.token, Some(TokenEntry::Registry(_))) {
                let ruled = d.writes.iter().filter(|write| {
                    let name = write.signature.split('(').next().unwrap_or_default();
                    ["approve", "transfer", "transferFrom"].contains(&name)
                        && write.checks.iter().any(|check| check.action.is_block())
                });
                shared.extend(ruled.map(|write| format!("{label} {}", write.name)));
            }
            let reads = |signature: &str| d.reads.iter().any(|read| read == signature);
            if manifest.extras.tokens.contains_key(label) {
                let wraps = ["asset()", "getUnderlyingToken()", "underlying()"];
                if matches!(&d.token, Some(TokenEntry::Own(own)) if own.underlying.is_none())
                    && wraps.into_iter().any(reads)
                {
                    wrappers.push(label.as_str());
                }
                continue;
            }
            let erc20 = ["symbol()", "decimals()", "balanceOf(address)"];
            // A token needs fixed addresses, so a claimed one cannot be declared.
            if d.claim.is_none() && (spent.contains(&label) || erc20.into_iter().all(reads)) {
                undeclared.push(label.as_str());
                continue;
            }
            contracts += 1;
            if d.name.is_none() {
                unnamed.push(label.as_str());
            }
        }
        if !unguarded.is_empty() {
            let message = format!(
                "calls rules that check nothing: {}; a contract found by a claim rule has no fixed address to check a call against. Give it addresses, or call it through a contract that has them",
                unguarded.join(", ")
            );
            self.push(Level::Warn, subject, message);
        }
        if !shared.is_empty() {
            let message = format!(
                "calls rules on a token Aomi lists: {}; publishing refuses them where Aomi checks that token for everyone. Remove them, and write spender: [<token>] under calls of the contract that spends it",
                shared.join(", ")
            );
            self.push(Level::Warn, subject, message);
        }
        if contracts > 1 && !unnamed.is_empty() {
            let message = format!(
                "contracts without a name: {}; people see an address such as 0xcfa1…b125 in its place. Write name: under each, such as \"Aave pool\"",
                unnamed.join(", ")
            );
            self.push(Level::Warn, subject, message);
        }
        if !undeclared.is_empty() {
            let message = format!(
                "tokens without a tokens entry: {}; people see them without their symbol and logo. Under tokens write <label>: aomi/tokens for one Aomi lists, or <label>: {{ symbol, name, decimals }} for your own",
                undeclared.join(", ")
            );
            self.push(Level::Warn, subject, message);
        }
        if !wrappers.is_empty() {
            let message = format!(
                "tokens that wrap another without underlying: {}; people cannot see what they stand for. Write underlying: <label of that token> in each tokens entry",
                wrappers.join(", ")
            );
            self.push(Level::Warn, subject, message);
        }
    }

    /// Packages with tools build with cargo for `wasm32-wasip2`, on the
    /// `rustc` cargo runs from `dir`: a Homebrew one shadows rustup's, whose
    /// targets it does not have.
    fn toolchain(&mut self, dir: &Path) {
        let run = |program: OsString, args: &[&str]| {
            Command::new(program)
                .args(args)
                .current_dir(dir)
                .output()
                .ok()
                .filter(|out| out.status.success())
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        };
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let (Some(_), Some(sysroot)) = (
            run("cargo".into(), &["--version"]),
            run(rustc, &["--print", "sysroot"]),
        ) else {
            return self.error(
                "toolchain",
                "cargo or rustc not found; a package with tools needs Rust (https://rustup.rs)"
                    .into(),
            );
        };
        let sysroot = Path::new(&sysroot);
        if sysroot.join("lib/rustlib/wasm32-wasip2").is_dir() {
            return;
        }
        // rustup keeps each toolchain in `toolchains/<name>`.
        let fix = match sysroot.parent().is_some_and(|p| p.ends_with("toolchains")) {
            true => "run rustup target add wasm32-wasip2",
            false => {
                "it is not rustup's: install Rust from https://rustup.rs, put ~/.cargo/bin first on PATH, then run rustup target add wasm32-wasip2"
            }
        };
        let message = format!(
            "the rustc in {} cannot build for wasm32-wasip2; {fix}",
            sysroot.display()
        );
        self.error("toolchain", message);
    }
}
