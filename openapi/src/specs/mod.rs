use crate::client::Mode;
use clap::{Args, ValueEnum};
use eyre::{Context, Result, bail};
use std::path::{Path, PathBuf};

mod apis_guru;
mod github;
mod meta;
mod well_known;

pub use meta::SpecMeta;

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum Source {
    /// Try every source in order: well-known → apis-guru → github.
    All,
    /// Well-known paths (e.g. https://api.<name>.com/openapi.json).
    WellKnown,
    /// APIs.guru curated directory (https://apis.guru).
    ApisGuru,
    /// Search GitHub for openapi.yaml/swagger.json files.
    Github,
}

#[derive(Args, Debug)]
pub struct GenSpecsArgs {
    /// Package name (e.g. "binance", "dune", "okx").
    pub name: String,

    /// Where to look for a spec.
    #[arg(long, value_enum, default_value_t = Source::All)]
    pub source: Source,

    /// Output path for the YAML spec. Defaults to packages/<name>/openapi.yaml
    /// (or crates/clients/<name>/openapi.yaml when --shared is set), resolved against
    /// the workspace root.
    #[arg(long)]
    pub out: Option<PathBuf>,

    /// Overwrite an existing spec at the output path.
    #[arg(long)]
    pub force: bool,

    /// Skip discovery and fetch directly from this URL. Implies --source well-known.
    #[arg(long)]
    pub from_url: Option<String>,

    /// Treat this API as a shared library (a crate under crates/clients/). Default is
    /// package-local — the spec, generated client, and tool layer all live inside
    /// `packages/<name>/`. Use --shared for big platforms (Binance, Bybit, …)
    /// where the same client is reused by multiple Aomi packages.
    #[arg(long)]
    pub shared: bool,
}

impl GenSpecsArgs {
    pub fn default_spec_path(&self, root: &Path) -> PathBuf {
        let mode = if self.shared {
            Mode::Shared
        } else {
            Mode::PackageLocal
        };
        mode.spec_path(root, &self.name)
    }
}

/// One candidate spec returned by a discovery source.
#[derive(Debug, Clone)]
pub struct SpecHit {
    /// Raw spec body (either YAML or JSON text).
    pub body: String,
    /// What format `body` is in. The cascade always normalises to YAML on disk.
    pub format: SpecFormat,
    /// Source URL the body was fetched from (provenance).
    pub source_url: String,
    /// Human-friendly source label ("well-known", "apis-guru", "github").
    pub source_kind: &'static str,
    /// Optional API version string from upstream metadata.
    pub version: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub enum SpecFormat {
    Yaml,
    Json,
}

pub fn run(args: GenSpecsArgs) -> Result<()> {
    let out_path = resolve_out_path(&args)?;
    if out_path.exists() && !args.force {
        bail!(
            "spec already exists at {}. Pass --force to overwrite.",
            out_path.display()
        );
    }

    println!("Searching for OpenAPI spec for `{}`...", args.name);
    let hit = cascade(&args.name, args.source, args.from_url.as_deref())?;

    let yaml_body = normalise_to_yaml(&hit)?;

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    std::fs::write(&out_path, &yaml_body)
        .with_context(|| format!("failed to write {}", out_path.display()))?;

    let meta = SpecMeta::from_hit(&args.name, &hit);
    let meta_path = out_path.with_extension("meta.json");
    std::fs::write(&meta_path, serde_json::to_string_pretty(&meta)?)
        .with_context(|| format!("failed to write {}", meta_path.display()))?;

    println!("✓ wrote {}", out_path.display());
    println!("✓ wrote {}", meta_path.display());
    println!("  source: {} ({})", hit.source_kind, hit.source_url);
    Ok(())
}

fn cascade(name: &str, source: Source, from_url: Option<&str>) -> Result<SpecHit> {
    let try_well_known = matches!(source, Source::All | Source::WellKnown) || from_url.is_some();
    let try_apis_guru = from_url.is_none() && matches!(source, Source::All | Source::ApisGuru);
    let try_github = from_url.is_none() && matches!(source, Source::All | Source::Github);

    if try_well_known {
        match well_known::find(name, from_url) {
            Ok(Some(hit)) => return Ok(hit),
            Ok(None) => println!("  well-known: no match"),
            Err(e) => println!("  well-known: error: {e:#}"),
        }
    }
    if try_apis_guru {
        match apis_guru::find(name) {
            Ok(Some(hit)) => return Ok(hit),
            Ok(None) => println!("  apis-guru: no match"),
            Err(e) => println!("  apis-guru: error: {e:#}"),
        }
    }
    if try_github {
        match github::find(name) {
            Ok(Some(hit)) => return Ok(hit),
            Ok(None) => println!("  github: no match"),
            Err(e) => println!("  github: error: {e:#}"),
        }
    }

    bail!(skill_handoff_message(name));
}

fn skill_handoff_message(name: &str) -> String {
    format!(
        "no spec found for `{name}` from any source.\n\n\
         If you know the spec's URL, retry with --from-url:\n\n  \
         aomi-openapi gen-specs {name} --from-url https://example.com/openapi.json\n\n\
         Otherwise, draft one from docs via the `aomi-package` skill in Claude Code:\n\n  \
         /aomi-package draft OpenAPI for {name} <docs-url>\n\n\
         The skill will produce packages/{name}/openapi.yaml from the name's docs."
    )
}

fn normalise_to_yaml(hit: &SpecHit) -> Result<String> {
    match hit.format {
        SpecFormat::Yaml => Ok(hit.body.clone()),
        SpecFormat::Json => {
            let value: serde_json::Value =
                serde_json::from_str(&hit.body).context("upstream JSON spec is invalid")?;
            serde_yaml::to_string(&value).context("failed to serialise spec to YAML")
        }
    }
}

fn resolve_out_path(args: &GenSpecsArgs) -> Result<PathBuf> {
    if let Some(p) = &args.out {
        return Ok(p.clone());
    }
    let root = project_root()?;
    Ok(args.default_spec_path(&root))
}

static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Sets the project root (`--root`).
pub(crate) fn set_root(root: PathBuf) {
    let _ = ROOT.set(root);
}

/// The project root: `--root`, else the nearest folder up from here whose
/// `aomi.yaml` has `project:` (an `aomi build init` project), else the
/// nearest with a Cargo `[workspace]`.
pub(crate) fn project_root() -> Result<PathBuf> {
    if let Some(root) = ROOT.get() {
        return Ok(root.clone());
    }
    let here = std::env::current_dir()?;
    let project = || {
        here.ancestors()
            .find(|dir| {
                std::fs::read_to_string(dir.join("aomi.yaml"))
                    .ok()
                    .and_then(|text| serde_yaml::from_str::<serde_yaml::Value>(&text).ok())
                    .is_some_and(|doc| doc.get("project").is_some())
            })
            .map(Path::to_path_buf)
    };
    let workspace = || {
        here.ancestors()
            .find(|dir| {
                std::fs::read_to_string(dir.join("Cargo.toml"))
                    .ok()
                    .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok())
                    .is_some_and(|doc| doc.contains_key("workspace"))
            })
            .map(Path::to_path_buf)
    };
    project().or_else(workspace).ok_or_else(|| {
        eyre::eyre!("no project root (aomi.yaml with project:) above {here:?}; pass --root")
    })
}

/// Package `name`'s folder: the root's `packages` entry whose
/// `aomi.yaml` names it, else `packages/<name>`.
pub(crate) fn package_dir(root: &Path, name: &str) -> PathBuf {
    let listed = std::fs::read_to_string(root.join("aomi.yaml"))
        .ok()
        .and_then(|text| serde_yaml::from_str::<serde_yaml::Value>(&text).ok())
        .and_then(|doc| {
            let packages = doc.get("packages")?.as_sequence()?.clone();
            packages.iter().find_map(|entry| {
                let path = root.join(entry.as_str()?);
                let text = std::fs::read_to_string(path.join("aomi.yaml")).ok()?;
                let doc: serde_yaml::Value = serde_yaml::from_str(&text).ok()?;
                (doc.get("package")?.get("name")?.as_str()? == name).then_some(path)
            })
        });
    listed.unwrap_or_else(|| root.join("packages").join(name))
}

pub(crate) fn fetch_text(url: &str) -> Result<String> {
    let client = http_client()?;
    let resp = client
        .get(url)
        .send()
        .with_context(|| format!("GET {url}"))?;
    let status = resp.status();
    let text = resp.text()?;
    if !status.is_success() {
        bail!("GET {url} returned {status}: {text}");
    }
    Ok(text)
}

pub(crate) fn http_client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("aomi-openapi/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .context("failed to build HTTP client")
}

pub(crate) fn detect_format(body: &str) -> SpecFormat {
    let trimmed = body.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        SpecFormat::Json
    } else {
        SpecFormat::Yaml
    }
}
