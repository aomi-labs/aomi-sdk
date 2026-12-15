use clap::Args;
use eyre::{Context, Result};
use std::path::Path;
use std::process::Command;

use crate::client::GenClientArgs;
use crate::specs::{GenSpecsArgs, Source};
use crate::specs::{package_dir, project_root};
use crate::tool::GenToolArgs;

#[derive(Args, Debug)]
pub struct NewArgs {
    /// Package name.
    pub name: String,

    /// Skip discovery and fetch directly from this URL.
    #[arg(long)]
    pub from_url: Option<String>,

    /// Non-interactive: include every operation as a tool.
    #[arg(long)]
    pub all: bool,

    /// Overwrite existing spec, generated client, and package sources.
    #[arg(long)]
    pub force: bool,

    /// Stop after gen-client (don't scaffold the package).
    #[arg(long)]
    pub no_tool: bool,

    /// Skip the final wasm32-wasip2 build of the package.
    #[arg(long)]
    pub no_build: bool,

    /// Put the spec and client in a shared crate under crates/clients/. Default is package-local.
    #[arg(long)]
    pub shared: bool,
}

pub fn run(args: NewArgs) -> Result<()> {
    let name = args.name.clone();

    println!("=== [1/3] gen-specs {name} ===");
    crate::specs::run(GenSpecsArgs {
        name: name.clone(),
        source: Source::All,
        out: None,
        force: args.force,
        from_url: args.from_url.clone(),
        shared: args.shared,
    })
    .with_context(|| "gen-specs failed")?;

    println!();
    println!("=== [2/3] gen-client {name} ===");
    crate::client::run(GenClientArgs {
        name: name.clone(),
        spec: None,
        out: None,
        force: args.force,
        shared: args.shared,
        check: false,
        preprocessed: None,
    })
    .with_context(|| "gen-client failed")?;

    if args.no_tool {
        println!();
        println!(
            "Stopped before gen-tool (--no-tool). Run `aomi-openapi gen-tool {name}` to scaffold."
        );
        return Ok(());
    }

    println!();
    println!("=== [3/3] gen-tool {name} ===");
    crate::tool::run(GenToolArgs {
        name: name.clone(),
        spec: None,
        out: None,
        all: args.all,
        force: args.force,
        shared: args.shared,
    })
    .with_context(|| "gen-tool failed")?;

    let root = project_root()?;
    if let Some(path) = list(&root, &name)? {
        println!("✓ listed {path} in {}", root.join("aomi.yaml").display());
    }

    if !args.no_build {
        println!();
        let manifest = package_dir(&root, &name).join("Cargo.toml");
        println!(
            "=== [verify] cargo build --manifest-path {} --target wasm32-wasip2 ===",
            manifest.display()
        );
        let status = Command::new("cargo")
            .args(["build", "--manifest-path"])
            .arg(&manifest)
            .args(["--target", "wasm32-wasip2"])
            .status()
            .with_context(|| "failed to spawn cargo")?;
        if !status.success() {
            eyre::bail!("wasm32-wasip2 build failed for {}", manifest.display());
        }
    }

    println!();
    println!("✓ new {name} complete");
    Ok(())
}

/// Lists `packages/<name>` in the root `aomi.yaml` (`packages:`), as
/// `aomi build new package` does; nothing when the root has no `project:` or
/// already lists the package. Returns the path it added. The rest of the
/// file, comments too, is left as written.
fn list(root: &Path, name: &str) -> Result<Option<String>> {
    let manifest = root.join("aomi.yaml");
    let Ok(text) = std::fs::read_to_string(&manifest) else {
        return Ok(None);
    };
    let doc: serde_yaml::Value = serde_yaml::from_str(&text)
        .with_context(|| format!("{} is not valid YAML", manifest.display()))?;
    if doc.get("project").is_none() {
        return Ok(None);
    }
    let folder = package_dir(root, name);
    let path = folder
        .strip_prefix(root)
        .unwrap_or(&folder)
        .to_string_lossy()
        .replace('\\', "/");
    let listed = doc.get("packages").and_then(serde_yaml::Value::as_sequence);
    if listed.is_some_and(|items| items.iter().any(|p| p.as_str() == Some(path.as_str()))) {
        return Ok(None);
    }
    std::fs::write(&manifest, with_package(&text, &path))
        .with_context(|| format!("failed to write {}", manifest.display()))?;
    Ok(Some(path))
}

/// `text` with `path` added to its `packages:` list: on the list's own line
/// when it is written inline, after its last item when it is a block, or as
/// a new `packages:` line.
fn with_package(text: &str, path: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    match lines.iter().position(|l| l.starts_with("packages:")) {
        Some(i) => {
            let rest = lines[i]["packages:".len()..].trim();
            if let Some(inner) = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
                let inner = inner.trim();
                out[i] = match inner.is_empty() {
                    true => format!("packages: [{path}]"),
                    false => format!("packages: [{inner}, {path}]"),
                };
            } else {
                let mut last = i;
                while last + 1 < lines.len() && lines[last + 1].trim_start().starts_with("- ") {
                    last += 1;
                }
                out.insert(last + 1, format!("  - {path}"));
            }
        }
        None => out.push(format!("packages: [{path}]")),
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_package_is_listed_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("aomi.yaml"), "project:\n  publisher: me\n").unwrap();
        assert_eq!(
            list(dir.path(), "demo").unwrap().as_deref(),
            Some("packages/demo")
        );
        assert_eq!(list(dir.path(), "demo").unwrap(), None);
        let text = std::fs::read_to_string(dir.path().join("aomi.yaml")).unwrap();
        assert_eq!(
            text,
            "project:\n  publisher: me\npackages: [packages/demo]\n"
        );
        // A block list gains an item; comments stay.
        assert_eq!(
            with_package(
                "# root\nproject:\n  publisher: me\npackages:\n  - a\nagents: []\n",
                "b"
            ),
            "# root\nproject:\n  publisher: me\npackages:\n  - a\n  - b\nagents: []\n"
        );
        // A Cargo workspace without a project root is left alone.
        let bare = tempfile::tempdir().unwrap();
        assert_eq!(list(bare.path(), "demo").unwrap(), None);
    }

    #[test]
    fn a_listed_package_is_found_by_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("aomi.yaml"),
            "project:\n  publisher: me\npackages: [tools/llama]\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("tools/llama")).unwrap();
        std::fs::write(
            dir.path().join("tools/llama/aomi.yaml"),
            "package:\n  name: defillama\n",
        )
        .unwrap();
        assert_eq!(
            package_dir(dir.path(), "defillama"),
            dir.path().join("tools/llama")
        );
        assert_eq!(
            package_dir(dir.path(), "other"),
            dir.path().join("packages/other")
        );
        assert_eq!(list(dir.path(), "defillama").unwrap(), None);
    }
}
