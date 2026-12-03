//! `init`, `new package|agent` and `tool add`: the files an author starts
//! from, each written so that it packs as it is.

use std::collections::BTreeMap;
use std::path::Path;

use aomi_spec::{CHAINS, PackageManifest, RootManifest, is_name};
use serde_json::{Value, json};
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

use crate::Refusal;

/// Where a package's `aomi.toml` finds its JSON Schema, for editors
/// (Taplo). A placeholder until the schema has a public URL: the copy
/// `init` writes at the project root, two folders up from
/// `packages/<name>/aomi.toml`.
const SCHEMA: &str = "../../aomi.schema.json";

/// `init`: a project at `dir` (its root `aomi.toml` and the schema copy)
/// with its first package, `packages/<name>`.
pub fn init(dir: &Path, publisher: &str, name: Option<String>) -> Result<Value, Refusal> {
    if !is_name(publisher) {
        return Err(name_invalid("publisher", publisher));
    }
    let manifest = dir.join("aomi.toml");
    if manifest.exists() {
        return Err(Refusal::new(
            "project_exists",
            format!("{} already exists", manifest.display()),
        ));
    }
    let name = match name {
        Some(name) => name,
        None => std::path::absolute(dir)
            .map_err(|e| Refusal::io(dir, e))?
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    if !is_name(&name) {
        return Err(Refusal::new(
            "name_invalid",
            format!("package {name:?} is not [a-z0-9-]; pass --name"),
        ));
    }
    let schema = serde_json::to_string_pretty(&PackageManifest::schema()).expect("JSON") + "\n";
    // Never over an author's file: a new one, or one already identical.
    let path = dir.join("aomi.schema.json");
    std::fs::create_dir_all(dir).map_err(|e| Refusal::io(dir, e))?;
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path);
    match created {
        Ok(mut file) => std::io::Write::write_all(&mut file, schema.as_bytes()),
        Err(_) if std::fs::read(&path).is_ok_and(|old| old == schema.as_bytes()) => Ok(()),
        Err(e) => Err(e),
    }
    .map_err(|e| Refusal::io(&path, e))?;
    write(
        &manifest,
        &format!("[project]\npublisher = \"{publisher}\"\n"),
    )?;
    let package = new_package(dir, &name)?;
    Ok(json!({ "root": dir.join("aomi.toml"), "package": package }))
}

/// `new package`: a text-only package (D1) at `packages/<name>`, listed in
/// the root. `tool add` gives it code.
pub fn new_package(root: &Path, name: &str) -> Result<Value, Refusal> {
    let (_, mut doc) = project(root)?;
    if !is_name(name) {
        return Err(name_invalid("package", name));
    }
    let path = format!("packages/{name}");
    let folder = root.join(&path);
    if folder.exists() {
        return Err(Refusal::new(
            "package_exists",
            format!("{} already exists", folder.display()),
        ));
    }
    write(
        &folder.join("aomi.toml"),
        &format!(
            "#:schema {SCHEMA}\n[package]\nname = \"{name}\"\ndescription = \"TODO: one line for the Library card: what it does, on which chains.\"\nworld = 1\nskills = [{{ id = \"{name}\", path = \"skills/{name}.md\", description = \"TODO: when to load this skill\" }}]\n"
        ),
    )?;
    write(
        &folder.join(format!("skills/{name}.md")),
        &format!(
            "# {name}\n\nTODO: when to use this package, the steps to take and the rules to keep.\n"
        ),
    )?;
    let mut entry = Table::new();
    entry["path"] = value(&path);
    tables(&mut doc, "packages")?.push(entry);
    write(&root.join("aomi.toml"), &doc.to_string())?;
    Ok(json!({ "package": name, "path": path }))
}

/// `new agent`: an `[[agents]]` entry listing every package of the root,
/// with its voice at `agents/<name>.md`.
pub fn new_agent(root: &Path, name: &str) -> Result<Value, Refusal> {
    let (manifest, mut doc) = project(root)?;
    if !is_name(name) {
        return Err(name_invalid("agent", name));
    }
    if manifest.agents.iter().any(|a| a.name == name) {
        return Err(Refusal::new(
            "agent_exists",
            format!("agent {name} is already in aomi.toml"),
        ));
    }
    let packages: Array = manifest
        .packages
        .iter()
        .filter_map(|p| std::fs::read_to_string(root.join(&p.path).join("aomi.toml")).ok())
        .filter_map(|text| PackageManifest::name(&text).ok())
        .map(|package| format!("{}/{package}", manifest.project.publisher))
        .collect();
    let voice = format!("agents/{name}.md");
    let text = format!("You are {name}. Answer in short, plain sentences.\n");
    let mut entry = Table::new();
    entry["name"] = value(name);
    entry["display_name"] = value(name);
    entry["voice"] = value(&voice);
    entry["chains"] = value(Array::from_iter(["evm", "svm"]));
    entry["packages"] = value(packages);
    entry["model_cost"] = value("builder");
    entry["audience"] = value("public");
    tables(&mut doc, "agents")?.push(entry);
    let updated = doc.to_string();
    RootManifest::parse(&updated)?.agent(
        name,
        &BTreeMap::from([(voice.clone(), text.clone())]),
        &CHAINS,
    )?;
    if !root.join(&voice).exists() {
        write(&root.join(&voice), &text)?;
    }
    write(&root.join("aomi.toml"), &updated)?;
    Ok(json!({ "agent": name, "voice": voice }))
}

/// `tool add`: a tool stub in `src/lib.rs`, listed in `aomi_sdk::package!`.
/// A text-only package gets its `Cargo.toml` and `src/lib.rs`.
pub fn tool_add(folder: &Path, name: &str) -> Result<Value, Refusal> {
    let manifest = folder.join("aomi.toml");
    let text = std::fs::read_to_string(&manifest).map_err(|_| {
        Refusal::new(
            "not_a_package",
            format!("{} has no aomi.toml", folder.display()),
        )
    })?;
    let package = PackageManifest::name(&text)?;
    let named = name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !named {
        return Err(Refusal::new(
            "name_invalid",
            format!("tool {name:?} is not [a-z][a-z0-9_]*"),
        ));
    }
    let ty: String = name
        .split('_')
        .flat_map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|c| c.to_ascii_uppercase())
                .into_iter()
                .chain(chars)
        })
        .collect();
    let stub = TOOL.replace("{ty}", &ty).replace("{name}", name);
    let lib = folder.join("src/lib.rs");
    let source = match std::fs::read_to_string(&lib) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Refusal::io(&lib, e)),
        Err(_) => {
            if !folder.join("Cargo.toml").exists() {
                write(
                    &folder.join("Cargo.toml"),
                    &CARGO
                        .replace("{name}", &package)
                        .replace("{sdk}", &sdk_requirement()),
                )?;
            }
            format!("//! {package}: TODO: what its tools do.\n{stub}\naomi_sdk::package!({ty});\n")
        }
        Ok(source) => {
            if source.contains(&format!("const NAME: &'static str = \"{name}\";")) {
                return Err(Refusal::new(
                    "tool_exists",
                    format!("src/lib.rs already has a tool named {name}"),
                ));
            }
            let missing = || {
                Refusal::new(
                    "package_macro_missing",
                    "src/lib.rs has no aomi_sdk::package!(…); list the tool there yourself",
                )
            };
            let start = source.find("aomi_sdk::package!(").ok_or_else(missing)?;
            let end = start + source[start..].find(')').ok_or_else(missing)?;
            let listed = source[start + "aomi_sdk::package!(".len()..end]
                .trim()
                .trim_end_matches(',');
            let list = if listed.is_empty() {
                ty
            } else {
                format!("{listed}, {ty}")
            };
            format!(
                "{}\n{stub}\naomi_sdk::package!({list}{}",
                source[..start].trim_end(),
                &source[end..]
            )
        }
    };
    write(&lib, &source)?;
    Ok(json!({ "tool": name, "path": "src/lib.rs" }))
}

const CARGO: &str = r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"
publish = false

[lib]
crate-type = ["cdylib"]

[dependencies]
aomi-sdk = {sdk}
schemars = "1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
"#;

/// Where a new package takes `aomi-sdk` from. aomi-sdk 8 is not on crates.io
/// (the newest there is 7.0.0), so a package pins the git revision this
/// binary was built from (`build.rs`). Set this to `true` once 8.x is
/// published to write `aomi-sdk = "8"` instead; `aomi-openapi` has the same
/// switch in `openapi/src/client/mod.rs`.
const SDK_ON_CRATES_IO: bool = false;
const SDK_GIT: &str = "https://github.com/aomi-labs/aomi-sdk";

/// The `aomi-sdk` requirement a new package's `Cargo.toml` names.
fn sdk_requirement() -> String {
    let rev = env!("AOMI_SDK_GIT_REV");
    if SDK_ON_CRATES_IO {
        format!("\"{}\"", env!("CARGO_PKG_VERSION_MAJOR"))
    } else if rev.is_empty() {
        format!("{{ git = \"{SDK_GIT}\" }}")
    } else {
        format!("{{ git = \"{SDK_GIT}\", rev = \"{rev}\" }}")
    }
}

const TOOL: &str = r#"
#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct {ty}Args {
    /// TODO: what the model passes.
    query: String,
}

pub struct {ty};

impl aomi_sdk::Tool for {ty} {
    const NAME: &'static str = "{name}";
    const DESCRIPTION: &'static str = "TODO: what this tool does, for the model.";
    type Args = {ty}Args;

    async fn run(args: {ty}Args, _ctx: &aomi_sdk::Ctx) -> aomi_sdk::Result<aomi_sdk::Outcome> {
        Ok(aomi_sdk::Outcome::data(serde_json::json!({ "query": args.query })))
    }
}
"#;

/// The root `aomi.toml` at `root`, parsed and as an editable document.
fn project(root: &Path) -> Result<(RootManifest, DocumentMut), Refusal> {
    let path = root.join("aomi.toml");
    let missing = || {
        Refusal::new(
            "not_a_project",
            format!(
                "{} is not a project root: run aomi build init",
                root.display()
            ),
        )
    };
    let text = std::fs::read_to_string(&path).map_err(|_| missing())?;
    if !crate::is_root(&text) {
        return Err(missing());
    }
    let manifest = RootManifest::parse(&text)?;
    let doc = text
        .parse()
        .map_err(|e| Refusal::new("manifest_invalid", format!("aomi.toml: {e}")))?;
    Ok((manifest, doc))
}

fn tables<'a>(doc: &'a mut DocumentMut, key: &str) -> Result<&'a mut ArrayOfTables, Refusal> {
    doc.entry(key)
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| {
            Refusal::new(
                "manifest_invalid",
                format!("`{key}` in aomi.toml is not [[{key}]]"),
            )
        })
}

fn name_invalid(what: &str, name: &str) -> Refusal {
    Refusal::new("name_invalid", format!("{what} {name:?} is not [a-z0-9-]"))
}

fn write(path: &Path, text: &str) -> Result<(), Refusal> {
    path.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, text))
        .map_err(|e| Refusal::io(path, e))
}
