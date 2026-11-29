use clap::Args;
use eyre::{Context, Result};
use std::process::Command;

use crate::client::GenClientArgs;
use crate::specs::workspace_root;
use crate::specs::{GenSpecsArgs, Source};
use crate::tool::GenToolArgs;

#[derive(Args, Debug)]
pub struct NewPackageArgs {
    /// Platform name.
    pub platform: String,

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

pub fn run(args: NewPackageArgs) -> Result<()> {
    let platform = args.platform.clone();

    println!("=== [1/3] gen-specs {platform} ===");
    crate::specs::run(GenSpecsArgs {
        platform: platform.clone(),
        source: Source::All,
        out: None,
        force: args.force,
        from_url: args.from_url.clone(),
        shared: args.shared,
    })
    .with_context(|| "gen-specs failed")?;

    println!();
    println!("=== [2/3] gen-client {platform} ===");
    crate::client::run(GenClientArgs {
        platform: platform.clone(),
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
            "Stopped before gen-tool (--no-tool). Run `aomi-openapi gen-tool {platform}` to scaffold."
        );
        return Ok(());
    }

    println!();
    println!("=== [3/3] gen-tool {platform} ===");
    crate::tool::run(GenToolArgs {
        platform: platform.clone(),
        spec: None,
        out: None,
        all: args.all,
        force: args.force,
        shared: args.shared,
    })
    .with_context(|| "gen-tool failed")?;

    if !args.no_build {
        println!();
        let manifest = workspace_root()?
            .join("packages")
            .join(&platform)
            .join("Cargo.toml");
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
    println!("✓ new-package {platform} complete");
    Ok(())
}
