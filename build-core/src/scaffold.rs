//! `init`, `new package|agent` and `tool add`: the files an author starts
//! from, each written so that it packs as it is.

use std::collections::BTreeMap;
use std::path::Path;

use aomi_spec::yaml::Node;
use aomi_spec::{CHAINS, PackageManifest, RootManifest, is_name};
use serde_json::{Value, json};

use crate::Refusal;

/// Where a package's `aomi.yaml` finds its JSON Schema, for editors (the
/// YAML language server). A placeholder until the schema has a public URL:
/// the copy `init` writes at the project root, two folders up from
/// `packages/<name>/aomi.yaml`.
const SCHEMA: &str = "../../aomi.schema.json";

/// `init`: a project at `dir` (its root `aomi.yaml` and the schema copy)
/// with its first package, `packages/<name>`.
pub fn init(dir: &Path, publisher: &str, name: Option<String>) -> Result<Value, Refusal> {
    if !is_name(publisher) {
        return Err(name_invalid("publisher", publisher));
    }
    let manifest = dir.join("aomi.yaml");
    if manifest.exists() || dir.join("aomi.toml").exists() {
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
        &format!("{ROOT_SCHEMA_LINE}project:\n  publisher: {publisher}\n"),
    )?;
    let package = new_package(dir, &name)?;
    Ok(json!({ "root": manifest, "package": package }))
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
    package_files(
        &folder,
        name,
        "0.1.0",
        "TODO: one line for the Library card: what it does, on which chains.",
        "TODO: when to load this skill",
        &format!(
            "# {name}\n\nTODO: when to use this package, the steps to take and the rules to keep.\n"
        ),
    )?;
    list(&mut doc, "packages")?.push(Node::Str(path.clone()));
    write(&root.join("aomi.yaml"), &root_text(&doc))?;
    Ok(json!({ "package": name, "path": path }))
}

/// `new agent`: an `agents` entry listing every package of the root,
/// with its voice at `agents/<name>.md`.
pub fn new_agent(root: &Path, name: &str) -> Result<Value, Refusal> {
    let (manifest, mut doc) = project(root)?;
    if !is_name(name) {
        return Err(name_invalid("agent", name));
    }
    if manifest.agents.iter().any(|a| a.name == name) {
        return Err(Refusal::new(
            "agent_exists",
            format!("agent {name} is already in aomi.yaml"),
        ));
    }
    let packages: Vec<Node> = manifest
        .packages
        .iter()
        .filter_map(|p| std::fs::read_to_string(root.join(&p.path).join("aomi.yaml")).ok())
        .filter_map(|text| PackageManifest::head(&text).ok())
        .map(|head| Node::Str(format!("{}/{}", manifest.project.publisher, head.name)))
        .collect();
    let voice = format!("agents/{name}.md");
    let text = format!("You are {name}. Answer in short, plain sentences.\n");
    let s = |text: &str| Node::Str(text.to_owned());
    let entry = Node::Map(vec![
        ("name".into(), s(name)),
        ("display_name".into(), s(name)),
        ("voice".into(), s(&voice)),
        ("packages".into(), Node::Seq(packages)),
        ("model_cost".into(), s("person")),
        ("audience".into(), s("signed-in")),
    ]);
    list(&mut doc, "agents")?.push(entry);
    let updated = root_text(&doc);
    RootManifest::parse(&updated)?.agent(
        name,
        &BTreeMap::from([(voice.clone(), text.clone())]),
        &CHAINS,
    )?;
    if !root.join(&voice).exists() {
        write(&root.join(&voice), &text)?;
    }
    write(&root.join("aomi.yaml"), &updated)?;
    Ok(json!({ "agent": name, "voice": voice }))
}

/// `tool add`: a tool stub in `src/lib.rs`, listed in `aomi_sdk::package!`.
/// A text-only package gets its `Cargo.toml` and `src/lib.rs`.
pub fn tool_add(folder: &Path, name: &str) -> Result<Value, Refusal> {
    let manifest = folder.join("aomi.yaml");
    let text = std::fs::read_to_string(&manifest).map_err(|_| {
        Refusal::new(
            "not_a_package",
            format!("{} has no aomi.yaml", folder.display()),
        )
    })?;
    let package = PackageManifest::head(&text)?.name;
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
                let cargo = cargo_manifest(&package, &sdk_requirement());
                let doc = aomi_spec::yaml::load(&text)
                    .map_err(|e| Refusal::new("manifest_invalid", e.to_string()))?;
                let cargo = match doc.get("contracts") {
                    Some(Node::Map(entries))
                        if entries.iter().any(|(_, c)| c.get("abi").is_some()) =>
                    {
                        enable_evm(&cargo)?
                    }
                    _ => cargo,
                };
                write(&folder.join("Cargo.toml"), &cargo)?;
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

/// Only ABI bindings require a feature. IDLs generate address constants.
pub(crate) fn enable_evm(cargo: &str) -> Result<String, Refusal> {
    use toml_edit::{Array, DocumentMut};
    let mut doc = cargo
        .parse::<DocumentMut>()
        .map_err(|e| Refusal::new("manifest_invalid", format!("Cargo.toml: {e}")))?;
    let unsupported = || {
        Refusal::new(
            "manifest_invalid",
            r#"Cargo.toml: add "evm" to the features of your aomi-sdk dependency, then retry with a direct [dependencies] entry named aomi-sdk"#,
        )
    };
    let sdk = doc
        .get_mut("dependencies")
        .and_then(|deps| deps.get_mut("aomi-sdk"))
        .ok_or_else(unsupported)?;
    if let Some(version) = sdk.as_str() {
        let mut table = toml_edit::InlineTable::new();
        table.insert("version", version.into());
        *sdk = toml_edit::value(table);
    }
    let features = sdk
        .as_table_like_mut()
        .ok_or_else(unsupported)?
        .entry("features")
        .or_insert(toml_edit::value(Array::new()))
        .as_array_mut()
        .ok_or_else(unsupported)?;
    if features.iter().any(|f| f.as_str() == Some("evm")) {
        return Ok(cargo.to_owned());
    }
    features.push("evm");
    let updated = doc.to_string();
    Ok(if cargo.contains("\r\n") {
        updated.replace('\n', "\r\n")
    } else {
        updated
    })
}

#[test]
fn sdk_dependency_forms() {
    let string = "[dependencies]\r\naomi-sdk = \"8\"\r\n";
    let updated = enable_evm(string).unwrap();
    assert!(!updated.replace("\r\n", "").contains('\n'));
    let doc: toml::Table = updated.parse().unwrap();
    let sdk = &doc["dependencies"]["aomi-sdk"];
    assert_eq!(sdk["version"].as_str(), Some("8"));
    assert_eq!(sdk["features"][0].as_str(), Some("evm"));
    let ready = "[dependencies]\r\naomi-sdk = {version='8', features=['svm','evm']} # keep";
    assert_eq!(enable_evm(ready).unwrap(), ready);
    for custom in [
        "[dependencies]\nother = {package='aomi-sdk', version='8'}",
        "[target.'cfg(unix)'.dependencies]\naomi-sdk = '8'",
    ] {
        assert!(enable_evm(custom).unwrap_err().message.contains("evm"));
    }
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
pub(crate) fn sdk_requirement() -> String {
    match sdk_source().as_slice() {
        [("version", major)] => format!("\"{major}\""),
        keys => {
            let keys: Vec<String> = keys.iter().map(|(k, v)| format!("{k} = \"{v}\"")).collect();
            format!("{{ {} }}", keys.join(", "))
        }
    }
}

/// Where this SDK comes from, as `aomi-sdk` dependency keys: the major on
/// crates.io, else the git repository at the revision this binary was built
/// from. `migrate` moves an old pin to these.
pub(crate) fn sdk_source() -> Vec<(&'static str, String)> {
    let rev = env!("AOMI_SDK_GIT_REV");
    if SDK_ON_CRATES_IO {
        vec![("version", env!("CARGO_PKG_VERSION_MAJOR").to_owned())]
    } else if rev.is_empty() {
        vec![("git", SDK_GIT.to_owned())]
    } else {
        vec![("git", SDK_GIT.to_owned()), ("rev", rev.to_owned())]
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

/// Where a project root `aomi.yaml` finds its JSON Schema (the copy `init`
/// writes beside it).
const ROOT_SCHEMA_LINE: &str = "# yaml-language-server: $schema=aomi.schema.json\n";

/// The project root `aomi.yaml` at `root`, parsed and as an editable tree.
/// A 1.x root `aomi.toml` is refused, naming the converter.
fn project(root: &Path) -> Result<(RootManifest, Node), Refusal> {
    let path = root.join("aomi.yaml");
    let missing = || {
        Refusal::new(
            "not_a_project",
            format!(
                "{} is not a project root: run aomi build init",
                root.display()
            ),
        )
    };
    if !path.is_file() && root.join("aomi.toml").is_file() {
        return Err(Refusal::new("manifest_invalid", crate::MIGRATE));
    }
    let text = std::fs::read_to_string(&path).map_err(|_| missing())?;
    if aomi_spec::kind_of(&text) != Ok(aomi_spec::Kind::Project) {
        return Err(missing());
    }
    let manifest = RootManifest::parse(&text)?;
    let doc = aomi_spec::yaml::load(&text)
        .map_err(|e| Refusal::new("manifest_invalid", format!("aomi.yaml: {e}")))?;
    Ok((manifest, doc))
}

/// The list at `key` of the root tree, made when missing.
fn list<'a>(doc: &'a mut Node, key: &str) -> Result<&'a mut Vec<Node>, Refusal> {
    let Node::Map(entries) = doc else {
        return Err(Refusal::new("manifest_invalid", "aomi.yaml is not a map"));
    };
    if !entries.iter().any(|(k, _)| k == key) {
        entries.push((key.to_owned(), Node::Seq(Vec::new())));
    }
    match entries.iter_mut().find(|(k, _)| k == key) {
        Some((_, Node::Seq(items))) => Ok(items),
        _ => Err(Refusal::new(
            "manifest_invalid",
            format!("`{key}` in aomi.yaml is not a list"),
        )),
    }
}

/// The root tree written back (comments other than the schema line are not kept).
fn root_text(doc: &Node) -> String {
    format!("{ROOT_SCHEMA_LINE}{}", aomi_spec::yaml::emit(doc))
}

fn name_invalid(what: &str, name: &str) -> Refusal {
    Refusal::new("name_invalid", format!("{what} {name:?} is not [a-z0-9-]"))
}

pub(crate) fn write(path: &Path, text: &str) -> Result<(), Refusal> {
    path.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, text))
        .map_err(|e| Refusal::io(path, e))
}

pub(crate) fn package_files(
    folder: &Path,
    name: &str,
    version: &str,
    description: &str,
    when: &str,
    skill: &str,
) -> Result<(), Refusal> {
    let description = json!(description);
    let when = json!(when);
    write(
        &folder.join("aomi.yaml"),
        &format!(
            "# yaml-language-server: $schema={SCHEMA}\npackage:\n  name: {name}\n  display_name: {name}\n  description: {description}\n  version: {version}\n  engine: ^2.0\n  skills:\n    - {{ id: {name}, path: skills/{name}.md, description: {when} }}\n"
        ),
    )?;
    write(&folder.join(format!("skills/{name}.md")), skill)
}
pub(crate) fn cargo_manifest(name: &str, sdk: &str) -> String {
    CARGO.replace("{name}", name).replace("{sdk}", sdk)
}
