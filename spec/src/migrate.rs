//! The 1.x → 2.0 manifest converter behind `aomi-build-core migrate`: an
//! `aomi.toml` (and the `onchain.toml` it may name) becomes one `aomi.yaml`
//! that compiles to the same `descriptor.json`. `[tools.<name>]` leaves the
//! manifest: [`Migration::tools`] is what the caller writes into each Tool's
//! `WRITES` and `ICON`.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::vocabulary::{CHAINS, word};
use aomi_sandbox::yaml::{Node, emit};

/// A converted package.
#[derive(Debug)]
pub struct Migration {
    /// The new `aomi.yaml`.
    pub yaml: String,
    /// The 1.x file as the 2.0 validators read it (contracts merged in,
    /// keys 2.0 drops removed): what the "before" descriptor compiles from.
    pub before: Value,
    /// `[tools.<name>]`: (`writes`, `icon`) for each Tool.
    pub tools: BTreeMap<String, (Option<bool>, Option<String>)>,
    /// What changed beyond a rewrite, one line each.
    pub notes: Vec<String>,
}

/// A converted project root.
#[derive(Debug)]
pub struct RootMigration {
    /// The new root `aomi.yaml`.
    pub yaml: String,
    /// The 1.x root as parsed: what the new file must parse back to.
    pub before: crate::RootManifest,
    /// The package folders it lists.
    pub packages: Vec<String>,
}

/// Converts a 1.x project root `aomi.toml` (`[project]`, `[[packages]]
/// path`, `[[agents]]`) to the root `aomi.yaml` (`project`, `packages` as a
/// list of paths, `agents`).
pub fn migrate_root(aomi_toml: &str) -> Result<RootMigration, String> {
    let before = crate::RootManifest::from_toml_v1(aomi_toml).map_err(|e| e.message)?;
    let table: toml::Table = toml::from_str(aomi_toml).map_err(|e| format!("aomi.toml: {e}"))?;
    let root = serde_json::to_value(&table).map_err(|e| e.to_string())?;
    let mut file = vec![("project".to_owned(), node(&root["project"]))];
    let paths: Vec<String> = before.packages.iter().map(|p| p.path.clone()).collect();
    if !paths.is_empty() {
        file.push((
            "packages".to_owned(),
            Node::Seq(paths.iter().cloned().map(Node::Str).collect()),
        ));
    }
    if let Some(agents) = root.get("agents") {
        file.push(("agents".to_owned(), node(agents)));
    }
    Ok(RootMigration {
        yaml: emit(&Node::Map(file)),
        before,
        packages: paths,
    })
}

/// The contract keys of `aomi.toml` (and of the draft `onchain.toml`).
const CONTRACT_KEYS: [&str; 12] = [
    "address",
    "write",
    "approval_spender",
    "native_value",
    "check",
    "warn",
    "verify",
    "title",
    "name",
    "interface",
    "icon",
    "token",
];

/// Converts one package. `onchain` is the text of the file `[package]
/// onchain` names, if any; `exists` says whether a package-relative path is
/// a file (for `abi/<label>.json`).
pub fn migrate(
    aomi_toml: &str,
    onchain: Option<&str>,
    exists: &dyn Fn(&str) -> bool,
) -> Result<Migration, String> {
    let table: toml::Table = toml::from_str(aomi_toml).map_err(|e| format!("aomi.toml: {e}"))?;
    if table.contains_key("project") {
        return Err(
            "this is a project root aomi.toml: migrate converts it with its packages".into(),
        );
    }
    let mut root = serde_json::to_value(&table).map_err(|e| e.to_string())?;
    let mut notes = Vec::new();
    let package = root
        .get_mut("package")
        .and_then(Value::as_object_mut)
        .ok_or("aomi.toml has no [package]")?;
    let onchain_file = package.remove("onchain");
    // Contracts: inline [contracts] / [onchain], or the named file's [onchain].
    let mut contracts: Map<String, Value> = Map::new();
    for key in ["contracts", "onchain"] {
        if let Some(Value::Object(section)) = root.get(key) {
            contracts.extend(section.clone());
        }
    }
    if let Some(file) = &onchain_file {
        let text =
            onchain.ok_or_else(|| format!("[package] onchain names {file}; pass its text"))?;
        let extra: toml::Table = toml::from_str(text).map_err(|e| format!("{file}: {e}"))?;
        let extra = serde_json::to_value(&extra).map_err(|e| e.to_string())?;
        for key in ["contracts", "onchain"] {
            if let Some(Value::Object(section)) = extra.get(key) {
                contracts.extend(section.clone());
            }
        }
    }
    let map = root.as_object_mut().expect("a table");
    map.remove("onchain");
    map.remove("contracts");
    let tools_section = map.remove("tools");

    for (label, c) in &contracts {
        if let Some(key) = (c.as_object().into_iter().flatten())
            .map(|(k, _)| k)
            .find(|k| !CONTRACT_KEYS.contains(&k.as_str()))
        {
            return Err(format!("contracts.{label}: unknown key {key}"));
        }
    }

    // The source must be a valid 1.x package: what the sandbox enforces
    // (network allowlist and pacing, secret slots, limits) is checked first.
    let config: aomi_sandbox::PackageConfig =
        serde_json::from_value(root.clone()).map_err(|e| format!("aomi.toml: {e}"))?;
    config
        .validate()
        .map_err(|e| format!("aomi.toml: {}", e.message))?;

    // Before: the same sections, token entries included, so the proof
    // compares the token facts the descriptor binds too.
    let mut before = root.clone();
    if !contracts.is_empty() {
        before["contracts"] = Value::Object(contracts.clone());
    }

    // Tools leave the manifest.
    let mut tools = BTreeMap::new();
    for (name, t) in tools_section
        .as_ref()
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let writes = t.get("writes").and_then(Value::as_bool);
        let icon = t.get("icon").and_then(Value::as_str).map(str::to_owned);
        tools.insert(name.clone(), (writes, icon));
    }

    let p = root["package"].as_object().cloned().unwrap_or_default();
    let mut package = Vec::new();
    let mut put = |key: &str, value: Option<&Value>| {
        if let Some(value) = value {
            package.push((key.to_owned(), node(value)));
        }
    };
    put("name", p.get("name"));
    let display = p.get("display_name").or(p.get("name"));
    if p.get("display_name").is_none() {
        notes.push("package.display_name was missing; set to the name".into());
    }
    put("display_name", display);
    put("description", p.get("description"));
    put("version", p.get("version"));
    if let Some(engine) = p.get("engine").and_then(Value::as_str) {
        notes.push(format!("package.engine {engine} -> ^2.0"));
    }
    put("engine", Some(&json!("^2.0")));
    for key in ["chains", "icon", "tags", "skills", "guards"] {
        put(key, p.get(key));
    }
    if let Some(key) = p.keys().find(|k| {
        ![
            "name",
            "display_name",
            "description",
            "version",
            "engine",
            "chains",
            "icon",
            "tags",
            "skills",
            "guards",
        ]
        .contains(&k.as_str())
    }) {
        return Err(format!("package.{key}: no place in aomi.yaml"));
    }

    let mut yaml_contracts = Vec::new();
    let mut yaml_tokens = Vec::new();
    let mut yaml_calls = Vec::new();
    for (label, c) in &contracts {
        let c = c.as_object().cloned().unwrap_or_default();
        let address = c
            .get("address")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let family = address
            .keys()
            .next()
            .and_then(|chain| CHAINS.iter().find(|(n, ..)| n == chain))
            .map(|(_, f, _)| word(*f))
            .unwrap_or("evm");
        let mut entry = Vec::new();
        if let Some(name) = c.get("name") {
            entry.push(("name".to_owned(), node(name)));
        }
        let key = match family {
            "svm" => "idl",
            _ => "abi",
        };
        match c.get("interface").and_then(Value::as_str) {
            Some(path) => entry.push((key.to_owned(), Node::Str(path.to_owned()))),
            None => {
                let path = format!("{key}/{label}.json");
                if exists(&path) {
                    entry.push((key.to_owned(), Node::Str(path)));
                }
            }
        }
        entry.push(("addresses".to_owned(), node(&Value::Object(address))));
        if let Some(icon) = c.get("icon") {
            entry.push(("icon".to_owned(), node(icon)));
        }
        yaml_contracts.push((label.clone(), Node::Map(entry)));

        match c.get("token") {
            None => {}
            Some(Value::String(registry)) => {
                yaml_tokens.push((label.clone(), Node::Str(registry.clone())));
            }
            Some(Value::Object(own)) => {
                let mut t = Vec::new();
                for key in ["symbol", "name", "decimals", "underlying", "icon", "tags"] {
                    if let Some(v) = own.get(key) {
                        t.push((key.to_owned(), node(v)));
                    }
                }
                yaml_tokens.push((label.clone(), Node::Map(t)));
            }
            Some(other) => return Err(format!("contracts.{label}.token: {other} is not a token")),
        }

        let write: Vec<String> = (c
            .get("write")
            .and_then(Value::as_array)
            .into_iter()
            .flatten())
        .filter_map(|w| w.as_str().map(str::to_owned))
        .collect();
        let spender = c.get("approval_spender").filter(|s| **s != json!(false));
        let has_calls = !write.is_empty()
            || spender.is_some()
            || c.contains_key("verify")
            || c.contains_key("native_value");
        if !has_calls {
            continue;
        }
        let check = c
            .get("check")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let functions: Vec<(String, Node)> = (write.iter())
            .map(|w| (w.clone(), node(check.get(w).unwrap_or(&json!({})))))
            .collect();
        let mut calls = Vec::new();
        if let Some(spender) = spender {
            let value = match spender {
                Value::Object(by) if by.len() == 1 && by.contains_key("erc20") => {
                    by["erc20"].clone()
                }
                other => other.clone(),
            };
            calls.push(("spender".to_owned(), node(&value)));
        }
        if let Some(payable) = c.get("native_value") {
            calls.push(("payable".to_owned(), node(payable)));
        }
        if let Some(verify) = c.get("verify").and_then(Value::as_str) {
            let id = verify
                .strip_prefix("builtin/")
                .and_then(|rest| rest.split_once('/'))
                .map(|(_, id)| id)
                .ok_or_else(|| {
                    format!("contracts.{label}.verify: {verify} is not builtin/<family>/<id>")
                })?;
            calls.push(("guard".to_owned(), Node::Str(id.to_owned())));
        }
        calls.push(("functions".to_owned(), Node::Map(functions)));
        if let Some(warn) = c.get("warn") {
            calls.push(("warn".to_owned(), node(warn)));
        }
        if let Some(title) = c.get("title") {
            calls.push(("titles".to_owned(), node(title)));
        }
        yaml_calls.push((label.clone(), Node::Map(calls)));
    }

    // Permissions.
    let mut permissions = Vec::new();
    let network = root.get("network").cloned().unwrap_or(Value::Null);
    let hosts: Vec<String> = (network
        .get("hosts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten())
    .filter_map(|h| h.as_str().map(str::to_owned))
    .collect();
    let mut pace: Vec<Value> = (network
        .get("pace")
        .and_then(Value::as_array)
        .into_iter()
        .flatten())
    .cloned()
    .collect();
    let mut http = Vec::new();
    for host in &hosts {
        match pace.iter().position(|p| p["host"] == json!(host)) {
            Some(i) => http.push(node(&pace.remove(i))),
            None => http.push(Node::Str(host.clone())),
        }
    }
    // A second pace entry for an allowed host stays; one for a host the
    // allowlist does not name would widen it, and the source was invalid.
    if let Some(extra) = pace
        .iter()
        .find(|p| !hosts.iter().any(|h| p["host"] == json!(h)))
    {
        return Err(format!(
            "[network.pace] host {} is not in [network] hosts; fix the 1.x manifest first",
            extra["host"]
        ));
    }
    http.extend(pace.iter().map(node));
    if !http.is_empty() {
        permissions.push(("http".to_owned(), Node::Seq(http)));
    }
    if let Some(secrets) = root.get("secrets") {
        permissions.push(("secrets".to_owned(), node(secrets)));
    }
    if let Some(limits) = root.get("limits") {
        permissions.push(("limits".to_owned(), node(limits)));
    }
    if let Some(caps) = root.get("capabilities").and_then(Value::as_object) {
        if let Some(t) = caps.get("transactions") {
            permissions.push(("transactions".to_owned(), node(t)));
        }
        if let Some(s) = caps.get("signatures") {
            permissions.push(("signatures".to_owned(), node(s)));
        }
    }
    if let Some(key) = root
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k)
        .find(|k| {
            !["package", "network", "secrets", "limits", "capabilities"].contains(&k.as_str())
        })
    {
        return Err(format!("[{key}]: no place in aomi.yaml"));
    }

    let mut file = vec![("package".to_owned(), Node::Map(package))];
    if !yaml_contracts.is_empty() {
        file.push(("contracts".to_owned(), Node::Map(yaml_contracts)));
    }
    if !yaml_tokens.is_empty() {
        file.push(("tokens".to_owned(), Node::Map(yaml_tokens)));
    }
    if !yaml_calls.is_empty() {
        file.push(("calls".to_owned(), Node::Map(yaml_calls)));
    }
    if !permissions.is_empty() {
        file.push(("permissions".to_owned(), Node::Map(permissions)));
    }
    Ok(Migration {
        yaml: emit(&Node::Map(file)),
        before,
        tools,
        notes,
    })
}

/// JSON as a YAML node (keys in the JSON map's order).
fn node(value: &Value) -> Node {
    match value {
        Value::Null => Node::Null,
        Value::Bool(b) => Node::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Node::Int(i),
            None => Node::Float(n.as_f64().unwrap_or_default()),
        },
        Value::String(s) => Node::Str(s.clone()),
        Value::Array(items) => Node::Seq(items.iter().map(node).collect()),
        Value::Object(map) => Node::Map(map.iter().map(|(k, v)| (k.clone(), node(v))).collect()),
    }
}
