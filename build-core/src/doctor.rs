//! `doctor`: the server's own checks on a project, run locally without
//! compiling anything, and the toolchain a package with tools needs. It
//! warns about `[onchain]` writes and skill-named reads without a title;
//! `check` also lists untitled tools.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use aomi_spec::vocabulary::canonical_chain;
use aomi_spec::{CHAINS, RootManifest};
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

/// Checks `path`: a project root (`[project]` in its `aomi.toml`) with its
/// agents and packages, or one package folder.
pub fn run(path: &Path) -> Value {
    let mut doctor = Doctor::default();
    match std::fs::read_to_string(path.join("aomi.toml")) {
        Err(e) => doctor.error(".", format!("aomi.toml: {e}")),
        Ok(text) if crate::is_root(&text) => doctor.root(path, &text),
        Ok(_) => doctor.package(path, "."),
    }
    if doctor.code {
        doctor.toolchain();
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
        let written = text.parse::<toml::Table>().unwrap_or_default();
        let written = written.get("agents").and_then(toml::Value::as_array);
        for (agent, entry) in root.agents.iter().zip(written.into_iter().flatten()) {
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
    /// `generated/` still matches the `[onchain]` sections.
    fn package(&mut self, folder: &Path, subject: &str) {
        self.code |= folder.join("Cargo.toml").is_file();
        match crate::pack_unbuilt(folder) {
            Err(e) => self.error(subject, e.to_string()),
            Ok(bundle) => {
                let written = bundle
                    .member("aomi.toml")
                    .and_then(|text| std::str::from_utf8(text).ok()?.parse::<toml::Table>().ok());
                if let Some(package) = written.as_ref().and_then(|table| table.get("package")) {
                    self.old_spellings(subject, package);
                }
                let name = &bundle.manifest().config.package.name;
                if folder.file_name().is_some_and(|f| f != name.as_str()) {
                    let message = format!("the folder is not named after the package {name}");
                    self.push(Level::Warn, subject, message);
                }
                // The component is not built here: its tools are listed by check.
                let untitled = bundle.untitled(&[]);
                if !untitled.is_empty() {
                    let message = format!("no title: {}", untitled.join(", "));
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

    /// Packages with tools build with cargo for `wasm32-wasip2`.
    fn toolchain(&mut self) {
        let run = |program: &str, args: &[&str]| {
            Command::new(program)
                .args(args)
                .output()
                .ok()
                .filter(|out| out.status.success())
                .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        };
        if run("cargo", &["--version"]).is_none() {
            return self.error(
                "toolchain",
                "cargo not found; a package with tools needs Rust (https://rustup.rs)".into(),
            );
        }
        let targets = run("rustup", &["target", "list", "--installed"]);
        if !targets.is_some_and(|t| t.lines().any(|line| line.trim() == "wasm32-wasip2")) {
            self.error(
                "toolchain",
                "the wasm32-wasip2 target is missing: rustup target add wasm32-wasip2".into(),
            );
        }
    }
}
