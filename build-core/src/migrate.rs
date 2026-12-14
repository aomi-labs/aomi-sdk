//! `migrate`: a 1.x package folder to 2.0. `aomi.toml` (and the
//! `onchain.toml` it names) becomes `aomi.yaml`; in the Rust under `src/`,
//! `onchain!()` / `contracts!()` lines go (`package!` brings the contract
//! types now) and each `[tools.<name>]` becomes that Tool's `WRITES` and
//! `ICON`. It proves itself: the descriptor the old file compiles to and the
//! one the new file compiles to are compared byte for byte. Everything is
//! staged and checked first; a package that fails is left exactly as it was
//! and fails the command, so it can be fixed and migrated again.

use std::path::{Path, PathBuf};

use aomi_spec::PackageManifest;
use aomi_spec::migrate::migrate;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::Refusal;

/// Converts the package or project root at `folder`; into a copy at `out`
/// when given, else in place. A project root converts with every package it
/// lists, in the same pass.
pub fn run(folder: &Path, out: Option<&Path>) -> Result<Value, Refusal> {
    if let Some(out) = out {
        fresh_and_disjoint(folder, out)?;
    }
    let toml_path = folder.join("aomi.toml");
    let text = std::fs::read_to_string(&toml_path).map_err(|e| Refusal::io(&toml_path, e))?;
    if crate::is_root(&text) {
        return root(folder, out, &text);
    }
    package(folder, out, &text, folder)
}

/// A project root: its `aomi.yaml`, proved to parse to the same project
/// (packages, agents with their pins and wallet rules, each agent resolved
/// with its voice), then each listed package converted in place in the
/// target (the copy, or the folder itself). The root's `aomi.toml` is
/// replaced last, only when every package converted: a run with a failed
/// package fails and can be run again once it is fixed (packages already
/// converted are skipped).
fn root(folder: &Path, out: Option<&Path>, text: &str) -> Result<Value, Refusal> {
    let migration =
        aomi_spec::migrate::migrate_root(text).map_err(|e| Refusal::new("migrate", e))?;
    let target: PathBuf = match out {
        Some(out) => {
            copy_dir(folder, out)?;
            out.to_path_buf()
        }
        None => folder.to_path_buf(),
    };

    let after = aomi_spec::RootManifest::parse(&migration.yaml);
    let before = &migration.before;
    let (identical, failure) = match &after {
        Ok(after) => (after == before, None),
        Err(e) => (
            false,
            Some(format!("after: {}: {}", e.code.as_str(), e.message)),
        ),
    };
    // Each agent resolved (voice read, ids and pins checked) the same way.
    let mut agents = Vec::new();
    for agent in &before.agents {
        let mut files = std::collections::BTreeMap::new();
        if let Some(voice) = &agent.voice
            && let Ok(text) = std::fs::read_to_string(folder.join(voice))
        {
            files.insert(voice.clone(), text);
        }
        let resolve = |root: &aomi_spec::RootManifest| {
            root.agent(&agent.name, &files, &aomi_spec::CHAINS)
                .map_err(|e| e.message)
        };
        let resolved_before = resolve(before);
        let same = match &after {
            Ok(after) => resolve(after) == resolved_before,
            Err(_) => false,
        };
        agents.push(json!({
            "agent": agent.name,
            "packages": agent.packages.len(),
            "defaults": agent.defaults.len(),
            "resolved": resolved_before.is_ok(),
            "identical": same,
        }));
    }
    let project_identical = identical && agents.iter().all(|a| a["identical"] == true);
    let child = |dir: &Path| match std::fs::read_to_string(dir.join("aomi.toml")) {
        Ok(text) => package(dir, None, &text, &target)
            .unwrap_or_else(|r| json!({ "error": { "code": r.code, "message": r.message } })),
        Err(_) if dir.join("aomi.yaml").is_file() => json!({ "already_converted": true }),
        Err(_) => json!({ "error": { "code": "migrate", "message": "no aomi.toml" } }),
    };
    let mut packages = Vec::new();
    // A package converted by an earlier run that stopped is skipped.
    if project_identical {
        for path in &migration.packages {
            packages.push(json!({ "path": path, "result": child(&target.join(path)) }));
        }
        // Package folders the root does not list are converted too, so no
        // aomi.toml is left in the project.
        let mut unlisted = Vec::new();
        find_toml(&target, 0, &mut unlisted);
        let listed: Vec<PathBuf> = migration.packages.iter().map(|p| target.join(p)).collect();
        for dir in unlisted.into_iter().filter(|d| !listed.contains(d)) {
            let path = dir
                .strip_prefix(&target)
                .unwrap_or(&dir)
                .display()
                .to_string();
            packages.push(json!({ "path": path, "unlisted": true, "result": child(&dir) }));
        }
    }
    let failed: Vec<&str> = (packages.iter())
        .filter(|p| p["result"].get("error").is_some())
        .filter_map(|p| p["path"].as_str())
        .collect();
    let error = if !project_identical {
        Some("the project does not convert to the same project; nothing was changed".to_owned())
    } else if !failed.is_empty() {
        Some(format!(
            "{} of {} packages did not convert ({}); they and the project root keep their aomi.toml: fix them and run migrate again",
            failed.len(),
            packages.len(),
            failed.join(", ")
        ))
    } else {
        let yaml_path = target.join("aomi.yaml");
        std::fs::write(&yaml_path, &migration.yaml).map_err(|e| Refusal::io(&yaml_path, e))?;
        let old = target.join("aomi.toml");
        std::fs::remove_file(&old).map_err(|e| Refusal::io(&old, e))?;
        None
    };
    let mut report = json!({
        "root": target.display().to_string(),
        "project_identical": project_identical,
        "project": {
            "publisher": before.project.publisher,
            "packages": before.packages.len(),
            "agents": agents,
        },
        "failure": failure,
        "packages": packages,
    });
    if let Some(message) = error {
        report["error"] = json!({ "code": "migrate", "message": message });
    }
    Ok(report)
}

/// One package, staged: every new file's text, and the report. Nothing is
/// written yet.
struct Staged {
    yaml: String,
    /// The `onchain.toml` the old file named.
    onchain: Option<String>,
    /// Rust files under the package (relative path) with their new text.
    rust: Vec<(PathBuf, String)>,
    /// The SDK pin's owning manifest and its new text.
    pin: Option<(PathBuf, String)>,
    descriptor: Option<Vec<u8>>,
    report: Value,
}

impl Staged {
    fn failed(&self) -> bool {
        self.report.get("error").is_some()
    }
}

/// Converts and checks the package at `folder` in memory: the descriptor
/// proof, every `[tools.<name>]` placed, the SDK pin movable (`scope` is the
/// tree this migration converts, which the pin's owner must be in). A
/// failed check is an `error` in the report.
fn stage(folder: &Path, text: &str, scope: &Path) -> Result<Staged, Refusal> {
    let onchain_name = toml::from_str::<toml::Table>(text).ok().and_then(|t| {
        t.get("package")?
            .get("onchain")?
            .as_str()
            .map(str::to_owned)
    });
    let onchain = match &onchain_name {
        Some(name) => {
            let path = inside(folder, name)?;
            Some(std::fs::read_to_string(&path).map_err(|e| Refusal::io(&path, e))?)
        }
        None => None,
    };
    let exists = |path: &str| folder.join(path).is_file();
    let migration =
        migrate(text, onchain.as_deref(), &exists).map_err(|e| Refusal::new("migrate", e))?;
    let mut notes = migration.notes.clone();
    let pin = sdk_pin(folder, scope, &mut notes)?;
    let (rust, edits, unplaced) = stage_rust(folder, &migration.tools, &mut notes)?;

    // The proof: the old file's descriptor and the new file's, over the
    // same interface files.
    let before = PackageManifest::stored(&migration.before)
        .map_err(Refusal::from)
        .and_then(|m| Ok(m.compile_descriptor(folder)?));
    let after = PackageManifest::parse(&migration.yaml)
        .map_err(Refusal::from)
        .and_then(|m| Ok(m.compile_descriptor(folder)?));
    let sha = |b: &Option<Vec<u8>>| b.as_ref().map(|b| hex::encode(Sha256::digest(b)));
    let (identical, before_sha, after_sha, failure) = match (&before, &after) {
        (Ok(b), Ok(a)) => (b == a, sha(b), sha(a), None),
        (Err(e), _) => (
            false,
            None,
            None,
            Some(format!("before: {}: {}", e.code, e.message)),
        ),
        (_, Err(e)) => (
            false,
            None,
            None,
            Some(format!("after: {}: {}", e.code, e.message)),
        ),
    };
    let mut errors: Vec<String> = failure.iter().cloned().collect();
    if failure.is_none() && !identical {
        errors.push("the new aomi.yaml compiles to a different descriptor".into());
    }
    errors.extend(unplaced.iter().map(|name| {
        format!(
            "tool {name}: no `const NAME: &str = \"{name}\"` to place WRITES/ICON at; add them to its Tool by hand and remove [tools.{name}] from aomi.toml"
        )
    }));
    let mut report = json!({
        "package": folder.display().to_string(),
        "identical": identical,
        "descriptor_before": before_sha,
        "descriptor_after": after_sha,
        "failure": failure,
        "tools": migration.tools.len(),
        "rust": edits,
        "sdk_pin": pin.as_ref().map(|(owner, _)| owner.display().to_string()),
        "notes": notes,
    });
    if !errors.is_empty() {
        report["error"] = json!({
            "code": "migrate",
            "message": format!("{}; nothing was changed", errors.join("; ")),
        });
    }
    Ok(Staged {
        yaml: migration.yaml,
        onchain: onchain_name,
        rust,
        pin,
        descriptor: after.ok().flatten(),
        report,
    })
}

/// Stages the package at `folder` and, when every check passes, writes it
/// in place or into a fresh copy at `out`: the new files first, the old
/// manifests removed last.
fn package(folder: &Path, out: Option<&Path>, text: &str, scope: &Path) -> Result<Value, Refusal> {
    let staged = stage(folder, text, scope)?;
    if staged.failed() {
        return Ok(staged.report);
    }
    let target = match out {
        Some(out) => {
            copy_dir(folder, out)?;
            out
        }
        None => folder,
    };
    let write = |path: PathBuf, bytes: &[u8]| -> Result<(), Refusal> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Refusal::io(dir, e))?;
        }
        std::fs::write(&path, bytes).map_err(|e| Refusal::io(&path, e))
    };
    write(target.join("aomi.yaml"), staged.yaml.as_bytes())?;
    for (path, text) in &staged.rust {
        write(target.join(path), text.as_bytes())?;
    }
    if let Some((owner, text)) = &staged.pin {
        let canonical = folder.canonicalize().map_err(|e| Refusal::io(folder, e))?;
        // The owner as it sits in the target: a copy holds the package's own.
        let dest = match (owner.strip_prefix(folder)).or_else(|_| owner.strip_prefix(&canonical)) {
            Ok(relative) if out.is_some() => target.join(relative),
            _ => owner.clone(),
        };
        write(dest, text.as_bytes())?;
    }
    if let Some(descriptor) = &staged.descriptor {
        write(target.join("generated/descriptor.json"), descriptor)?;
    }
    for old in std::iter::once("aomi.toml").chain(staged.onchain.as_deref()) {
        let path = target.join(old);
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| Refusal::io(&path, e))?;
        }
    }
    let mut report = staged.report;
    report["package"] = json!(target.display().to_string());
    Ok(report)
}

/// The Rust under `folder/src` with macro lines removed and Tool consts
/// added: each changed file (relative path) with its new text, the edits,
/// and the tools no `const NAME` was found for.
#[allow(clippy::type_complexity)]
fn stage_rust(
    folder: &Path,
    tools: &std::collections::BTreeMap<String, (Option<bool>, Option<String>)>,
    notes: &mut Vec<String>,
) -> Result<(Vec<(PathBuf, String)>, Vec<String>, Vec<String>), Refusal> {
    let mut staged = Vec::new();
    let mut edits = Vec::new();
    let mut files = Vec::new();
    collect_rs(&folder.join("src"), &mut files);
    let mut placed = std::collections::BTreeSet::new();
    for file in files {
        let text = std::fs::read_to_string(&file).map_err(|e| Refusal::io(&file, e))?;
        let relative = file.strip_prefix(folder).unwrap_or(&file).to_path_buf();
        let shown = relative.display();
        let mut out = String::with_capacity(text.len());
        let mut changed = false;
        for line in text.lines() {
            let t = line.trim();
            let is_macro = [
                "aomi_sdk::onchain!(",
                "aomi_sdk::contracts!(",
                "onchain!(",
                "contracts!(",
            ]
            .iter()
            .any(|m| t.starts_with(m))
                && t.ends_with(");");
            if is_macro {
                if !t.contains("!()") {
                    notes.push(format!(
                        "{shown}: `{t}` names a folder; package! reads the crate's own generated/descriptor.json"
                    ));
                }
                edits.push(format!("{shown}: removed `{t}`"));
                changed = true;
                continue;
            }
            out.push_str(line);
            out.push('\n');
            for (name, (writes, icon)) in tools {
                let named = [
                    format!("const NAME: &'static str = \"{name}\";"),
                    format!("const NAME: &str = \"{name}\";"),
                ];
                if named.iter().any(|n| t == n) {
                    let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
                    if let Some(w) = writes {
                        out.push_str(&format!(
                            "{indent}const WRITES: Option<bool> = Some({w});\n"
                        ));
                    }
                    if let Some(icon) = icon {
                        out.push_str(&format!(
                            "{indent}const ICON: Option<&'static str> = Some({icon:?});\n"
                        ));
                    }
                    placed.insert(name.clone());
                    edits.push(format!("{shown}: tool {name} WRITES/ICON"));
                    changed = true;
                }
            }
        }
        if changed {
            staged.push((relative, out));
        }
    }
    // A tool with nothing to move needs no const.
    let unplaced = (tools.iter())
        .filter(|(name, (writes, icon))| {
            !placed.contains(*name) && (writes.is_some() || icon.is_some())
        })
        .map(|(name, _)| name.clone())
        .collect();
    Ok((staged, edits, unplaced))
}

/// Folders below `dir` (three levels at most) holding a package `aomi.toml`.
fn find_toml(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let skip = path.file_name().is_some_and(|n| {
            ["target", ".git", "node_modules"].contains(&n.to_str().unwrap_or(""))
        });
        if !path.is_dir() || skip {
            continue;
        }
        if path.join("aomi.toml").is_file() {
            out.push(path.clone());
        }
        if depth < 2 {
            find_toml(&path, depth + 1, out);
        }
    }
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// `out` must be a new folder that neither holds nor sits inside `folder`:
/// migration never deletes or overwrites anything it did not write.
fn fresh_and_disjoint(folder: &Path, out: &Path) -> Result<(), Refusal> {
    if out.exists() {
        return Err(Refusal::new(
            "out_exists",
            format!("{} exists; give --out a new folder", out.display()),
        ));
    }
    let source = folder.canonicalize().map_err(|e| Refusal::io(folder, e))?;
    // The nearest existing ancestor, resolved, then the rest as written.
    let absolute = std::path::absolute(out).map_err(|e| Refusal::io(out, e))?;
    let mut existing = absolute.as_path();
    let mut rest = Vec::new();
    while !existing.exists() {
        rest.push(existing.file_name().unwrap_or_default().to_owned());
        existing = existing.parent().unwrap_or(Path::new("/"));
    }
    let mut dest = existing
        .canonicalize()
        .map_err(|e| Refusal::io(existing, e))?;
    dest.extend(rest.iter().rev());
    if dest.starts_with(&source) || source.starts_with(&dest) {
        return Err(Refusal::new(
            "out_overlaps",
            format!(
                "--out {} overlaps the package {}; give a folder outside it",
                out.display(),
                folder.display()
            ),
        ));
    }
    Ok(())
}

/// A path the manifest names, resolved inside `folder` (no absolute path,
/// no `..`, no link that leaves it).
fn inside(folder: &Path, name: &str) -> Result<PathBuf, Refusal> {
    let relative = Path::new(name);
    let plain = relative
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    let outside = || {
        Refusal::new(
            "migrate",
            format!("package.onchain {name} is not a file inside the package"),
        )
    };
    if !plain {
        return Err(outside());
    }
    let path = folder.join(relative);
    let root = folder.canonicalize().map_err(|e| Refusal::io(folder, e))?;
    let resolved = path.canonicalize().map_err(|e| Refusal::io(&path, e))?;
    if !resolved.starts_with(&root) {
        return Err(outside());
    }
    Ok(path)
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), Refusal> {
    std::fs::create_dir_all(to).map_err(|e| Refusal::io(to, e))?;
    let entries = std::fs::read_dir(from).map_err(|e| Refusal::io(from, e))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if name == "target" || name == ".git" {
            continue;
        }
        let dest = to.join(&name);
        let kind = entry.file_type().map_err(|e| Refusal::io(&path, e))?;
        if kind.is_dir() {
            copy_dir(&path, &dest)?;
        } else if kind.is_file() {
            std::fs::copy(&path, &dest).map_err(|e| Refusal::io(&path, e))?;
        }
    }
    Ok(())
}

/// The keys that say where a dependency comes from.
const SOURCE_KEYS: [&str; 7] = ["version", "git", "rev", "branch", "tag", "path", "registry"];

/// A4: the `aomi-sdk` requirement the package at `folder` builds with,
/// moved to this SDK at the manifest that owns it: the package's own
/// `Cargo.toml`, or the workspace's `[workspace.dependencies]` when it
/// inherits (`workspace = true`), with a git pin of
/// `aomi-progenitor-client` beside it. Features, `default-features`, `optional`
/// and inheritance stay. Returns the owning manifest and its new text, or
/// `None` when nothing changes. An owner outside `scope` (what this
/// migration converts) that still pins another SDK is refused: changing it
/// would move every other package of that workspace too. A path
/// dependency is left as written, with a note.
fn sdk_pin(
    folder: &Path,
    scope: &Path,
    notes: &mut Vec<String>,
) -> Result<Option<(PathBuf, String)>, Refusal> {
    let own = folder.join("Cargo.toml");
    let Ok(text) = std::fs::read_to_string(&own) else {
        return Ok(None);
    };
    let doc: toml_edit::DocumentMut =
        (text.parse()).map_err(|e| Refusal::new("migrate", format!("{}: {e}", own.display())))?;
    let entries = dependency_tables(doc.as_table());
    let found: Vec<&toml_edit::Item> = (entries.iter()).filter_map(|t| t.get("aomi-sdk")).collect();
    if found.is_empty() {
        return Ok(None);
    }
    let inherits =
        (found.iter()).any(|i| i.get("workspace").and_then(|w| w.as_bool()) == Some(true));
    let owner = match inherits {
        true => workspace_root(folder).ok_or_else(|| {
            Refusal::new(
                "sdk_pin",
                format!(
                    "{}: aomi-sdk is inherited (workspace = true) but no workspace Cargo.toml is above it",
                    own.display()
                ),
            )
        })?,
        false => own.clone(),
    };
    let text = match inherits {
        true => std::fs::read_to_string(&owner).map_err(|e| Refusal::io(&owner, e))?,
        false => text,
    };
    let mut doc: toml_edit::DocumentMut =
        (text.parse()).map_err(|e| Refusal::new("migrate", format!("{}: {e}", owner.display())))?;
    let source = crate::scaffold::sdk_source();
    let mut changed = false;
    let mut moved = |item: &mut toml_edit::Item| {
        if item.get("path").is_some() {
            notes.push(format!(
                "{}: aomi-sdk is a path dependency; point it at an SDK {} checkout",
                owner.display(),
                env!("CARGO_PKG_VERSION_MAJOR")
            ));
            return;
        }
        let current: Vec<(String, String)> = SOURCE_KEYS
            .iter()
            .filter_map(|k| Some((k.to_string(), item.get(k)?.as_str()?.to_owned())))
            .chain(item.as_str().map(|v| ("version".to_owned(), v.to_owned())))
            .collect();
        let wanted: Vec<(String, String)> = (source.iter())
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        if current == wanted {
            return;
        }
        let mut table = toml_edit::InlineTable::new();
        for (key, value) in &source {
            table.insert(*key, value.as_str().into());
        }
        if let Some(old) = item.as_table_like() {
            for (key, value) in old.iter() {
                if !SOURCE_KEYS.contains(&key)
                    && let Some(value) = value.as_value()
                {
                    table.insert(key, value.clone());
                }
            }
        }
        table.fmt();
        *item = toml_edit::Item::Value(table.into());
        changed = true;
    };
    // The generated-client runtime depends on aomi-sdk: a git pin of it
    // moves with the SDK, or the package links two SDKs.
    let crates: &[&str] = match source.first() {
        Some(("git", _)) => &["aomi-sdk", "aomi-progenitor-client"],
        _ => &["aomi-sdk"],
    };
    let tables = match inherits {
        true => (doc.get_mut("workspace"))
            .and_then(|w| w.get_mut("dependencies"))
            .and_then(|d| d.as_table_like_mut())
            .into_iter()
            .collect(),
        false => dependency_tables_mut(doc.as_table_mut()),
    };
    for table in tables {
        for name in crates {
            if let Some(item) = table.get_mut(name) {
                moved(item);
            }
        }
    }
    if !changed {
        return Ok(None);
    }
    let inside = |p: &Path| p.canonicalize().ok();
    if inside(&owner)
        .zip(inside(scope))
        .is_none_or(|(o, s)| !o.starts_with(&s))
    {
        let wanted: Vec<String> = source
            .iter()
            .map(|(k, v)| format!("{k} = \"{v}\""))
            .collect();
        return Err(Refusal::new(
            "sdk_pin",
            format!(
                "aomi-sdk comes from {}, outside this migration, and pins an older SDK; migrate the project root, or set aomi-sdk = {{ {} }} there and run migrate again",
                owner.display(),
                wanted.join(", ")
            ),
        ));
    }
    Ok(Some((owner, doc.to_string())))
}

/// The dependency tables of a Cargo manifest: `[dependencies]`,
/// `[dev-dependencies]`, `[build-dependencies]` and each target's.
fn dependency_tables(doc: &toml_edit::Table) -> Vec<&dyn toml_edit::TableLike> {
    let keys = ["dependencies", "dev-dependencies", "build-dependencies"];
    let mut out: Vec<&dyn toml_edit::TableLike> = (keys.iter())
        .filter_map(|k| doc.get(k)?.as_table_like())
        .collect();
    for (_, target) in doc
        .get("target")
        .and_then(|t| t.as_table_like())
        .into_iter()
        .flat_map(|t| t.iter())
    {
        out.extend(keys.iter().filter_map(|k| target.get(k)?.as_table_like()));
    }
    out
}

fn dependency_tables_mut(doc: &mut toml_edit::Table) -> Vec<&mut dyn toml_edit::TableLike> {
    let keys = ["dependencies", "dev-dependencies", "build-dependencies"];
    let mut out: Vec<&mut dyn toml_edit::TableLike> = Vec::new();
    for (key, item) in doc.iter_mut() {
        if keys.contains(&key.get()) {
            out.extend(item.as_table_like_mut());
        } else if key.get() == "target"
            && let Some(targets) = item.as_table_like_mut()
        {
            for (_, target) in targets.iter_mut() {
                if let Some(target) = target.as_table_like_mut() {
                    for (key, item) in target.iter_mut() {
                        if keys.contains(&key.get()) {
                            out.extend(item.as_table_like_mut());
                        }
                    }
                }
            }
        }
    }
    out
}

/// The nearest `Cargo.toml` with a `[workspace]` above `folder`.
fn workspace_root(folder: &Path) -> Option<PathBuf> {
    let start = folder.canonicalize().ok()?;
    start
        .ancestors()
        .skip(1)
        .map(|d| d.join("Cargo.toml"))
        .find(|path| {
            std::fs::read_to_string(path)
                .ok()
                .and_then(|t| t.parse::<toml_edit::DocumentMut>().ok())
                .is_some_and(|doc| doc.contains_key("workspace"))
        })
}
