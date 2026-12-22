//! Materialize a hosted draft in a fresh workspace. Only the host selects the SDK.
use crate::{
    Refusal,
    scaffold::{self, write},
};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct Draft {
    publisher: String,
    name: String,
    version: String,
    description: String,
    skill: String,
    rust: Option<String>,
    fixture: Option<Map<String, Value>>,
}

pub(crate) fn prepare(input: &str, root: &Path) -> Result<PathBuf, Refusal> {
    let invalid = || {
        Refusal::new(
            "draft_invalid",
            "Check the publisher, package name, version, description, skill and Rust fixture.",
        )
    };
    let draft: Draft = serde_json::from_str(input).map_err(|_| invalid())?;
    let Draft {
        publisher,
        name,
        version,
        description,
        skill,
        rust,
        fixture,
    } = draft;
    if !aomi_spec::is_name(&publisher)
        || publisher.len() > 64
        || !aomi_spec::is_name(&name)
        || name.len() > 64
        || !name.starts_with(|c: char| c.is_ascii_lowercase())
        || name.contains("--")
        || name.ends_with('-')
        || version.split('.').count() != 3
        || !version
            .split('.')
            .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        || description.trim().is_empty()
        || description.chars().count() > 240
        || skill.trim().is_empty()
        || skill.chars().count() > 16000
        || rust.is_some() != fixture.is_some()
        || rust.as_ref().is_some_and(|s| s.trim().is_empty())
    {
        return Err(invalid());
    }
    let folder = root.join("packages").join(&name);
    write(
        &root.join("aomi.yaml"),
        &format!("project:\n  publisher: {publisher}\npackages: [packages/{name}]\n"),
    )?;
    scaffold::package_files(
        &folder,
        &name,
        &version,
        description.trim(),
        description.trim(),
        &skill,
    )?;
    if let (Some(src), Some(case)) = (rust, fixture) {
        let dependency = if let Some(path) = std::env::var_os("AOMI_SDK_ROOT") {
            let sdk = PathBuf::from(path);
            let lock = sdk.join("Cargo.lock");
            std::fs::copy(&lock, folder.join("Cargo.lock")).map_err(|e| Refusal::io(&lock, e))?;
            format!(
                "{{ path = {} }}",
                toml::Value::String(sdk.join("sdk").display().to_string())
            )
        } else {
            scaffold::sdk_requirement()
        };
        write(
            &folder.join("Cargo.toml"),
            &scaffold::cargo_manifest(&name, &dependency),
        )?;
        write(&folder.join("src/lib.rs"), &src)?;
        write(
            &folder.join("fixtures/browser.json"),
            &Value::Object(case).to_string(),
        )?;
    }
    Ok(folder)
}
