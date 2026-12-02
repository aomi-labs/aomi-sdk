//! `doctor`: the server's own checks on a project, run locally without
//! compiling anything, and the toolchain a package with tools needs.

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
    doctor.inspect(path, ".", true);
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

    fn inspect(&mut self, dir: &Path, subject: &str, allow_project: bool) {
        let text = match std::fs::read_to_string(dir.join("aomi.toml")) {
            Ok(text) => text,
            Err(e) => return self.error(subject, format!("aomi.toml: {e}")),
        };
        let manifest = match text.parse::<toml::Table>() {
            Ok(table) => table,
            Err(e) => return self.error(subject, format!("aomi.toml: {e}")),
        };
        if allow_project && manifest.contains_key("project") {
            for agent in manifest
                .get("agents")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
            {
                let name = agent
                    .get("name")
                    .and_then(toml::Value::as_str)
                    .unwrap_or(subject);
                self.chain_spellings(name, agent);
                if agent
                    .get("wallet_rules")
                    .and_then(|rules| rules.get("families"))
                    .is_some()
                {
                    self.push(Level::Warn, name, "remove wallet_rules.families; wallet families are derived from the agent's chains".into());
                }
            }
            self.root(dir, &text);
        } else {
            if let Some(package) = manifest.get("package") {
                self.chain_spellings(subject, package);
            }
            self.package(dir, subject);
        }
    }

    fn chain_spellings(&mut self, subject: &str, entry: &toml::Value) {
        if let Some(chains) = entry.get("chains").and_then(toml::Value::as_array) {
            for chain in chains.iter().filter_map(toml::Value::as_str) {
                let spelling = canonical_chain(chain);
                if chain != spelling {
                    self.push(
                        Level::Warn,
                        subject,
                        format!("in chains, write {spelling:?} for {chain:?}"),
                    );
                }
            }
        }
    }

    fn root(&mut self, dir: &Path, text: &str) {
        let root = match RootManifest::parse(text) {
            Ok(root) => root,
            Err(e) => return self.error(".", e.to_string()),
        };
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
            self.inspect(&dir.join(&package.path), &package.path, false);
        }
    }

    /// The bundle checks without building the component, and whether
    /// `generated/` still matches the `[onchain]` sections.
    fn package(&mut self, folder: &Path, subject: &str) {
        self.code |= folder.join("Cargo.toml").is_file();
        match crate::pack_unbuilt(folder) {
            Err(e) => self.error(subject, e.to_string()),
            Ok(bundle) => {
                let name = &bundle.manifest().config.package.name;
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
