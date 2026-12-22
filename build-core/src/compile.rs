//! Resolve one package component, including projects with a shared target directory.
use std::path::{Path, PathBuf};
use std::process::Command;

use aomi_spec::PackageManifest;
use serde_json::Value;

use crate::{Refusal, generate, read_manifest};

pub fn component(
    folder: &Path,
    wasm: Option<PathBuf>,
    no_build: bool,
    offline: bool,
    hosted: bool,
) -> Result<Option<PathBuf>, Refusal> {
    let manifest = PackageManifest::parse(&read_manifest(folder)?.1)?;
    let source = folder.join("src").is_dir();
    if source && no_build && wasm.is_none() {
        return Err(Refusal::new(
            "usage",
            format!(
                "--no-build needs --wasm {}=<path>",
                manifest.config.package.name
            ),
        ));
    }
    let compiling = source && wasm.is_none();
    if !manifest.contracts.is_empty() || (compiling && folder.join(generate::DESCRIPTOR).exists()) {
        let descriptor = manifest.compile_descriptor(folder)?;
        generate::write(folder, descriptor.as_deref())?;
    }
    if !compiling {
        return Ok(wasm);
    }
    let manifest = folder.join("Cargo.toml");
    let manifest = manifest
        .canonicalize()
        .map_err(|e| Refusal::io(&manifest, e))?;
    let mut cargo = Command::new("cargo");
    cargo.current_dir(folder).args([
        "build",
        "--release",
        "--target",
        "wasm32-wasip2",
        "--message-format=json-render-diagnostics",
    ]);
    if offline {
        cargo.arg("--offline");
    }
    // Local callers inherit live diagnostics. Hosted failures travel in JSON.
    if !hosted {
        cargo.stderr(std::process::Stdio::inherit());
    }
    let output = cargo
        .output()
        .map_err(|e| Refusal::new("compile", format!("cargo build: {e}")))?;
    if !output.status.success() {
        return Err(Refusal::new(
            "compile",
            if hosted {
                String::from_utf8_lossy(&output.stderr).trim().to_owned()
            } else {
                format!("cargo build failed ({})", output.status)
            },
        ));
    }
    artifact(&manifest, &output.stdout).map(Some)
}

fn artifact(manifest: &Path, messages: &[u8]) -> Result<PathBuf, Refusal> {
    for line in messages.split(|b| *b == b'\n') {
        let Ok(message) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if message["reason"] != "compiler-artifact"
            || message["manifest_path"].as_str().map(Path::new) != Some(manifest)
        {
            continue;
        }
        if let Some(path) = message["filenames"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|p| p.ends_with(".wasm"))
        {
            return Ok(path.into());
        }
    }
    Err(Refusal::new(
        "compile",
        format!("cargo built no .wasm for {}", manifest.display()),
    ))
}

#[test]
fn selects_only_the_requested_manifest() {
    let output = br#"{"reason":"compiler-artifact","manifest_path":"/dep/Cargo.toml","filenames":["dep.wasm"]}
{"reason":"compiler-artifact","manifest_path":"/pkg/Cargo.toml","filenames":["lib.rlib","custom-name.wasm"]}"#;
    assert_eq!(
        artifact(Path::new("/pkg/Cargo.toml"), output).unwrap(),
        Path::new("custom-name.wasm")
    );
    assert!(artifact(Path::new("/other/Cargo.toml"), output).is_err());
}
