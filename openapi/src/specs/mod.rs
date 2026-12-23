use crate::client::Mode;
use clap::{Args, ValueEnum};
use eyre::{Context, Result, bail};
use serde::{Deserialize, Deserializer};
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

/// The version keys an OpenAPI document has at its top level. `None` is a key
/// that is absent; a `null` one is `Some(Null)`.
#[derive(Deserialize)]
struct Version {
    #[serde(default, deserialize_with = "present")]
    openapi: Option<serde_yaml::Value>,
    #[serde(default, deserialize_with = "present")]
    swagger: Option<serde_yaml::Value>,
}

fn present<'de, D: Deserializer<'de>>(value: D) -> Result<Option<serde_yaml::Value>, D::Error> {
    serde_yaml::Value::deserialize(value).map(Some)
}

impl SpecHit {
    /// Reads `body` as a candidate spec: `None` when it is some other document,
    /// an error when it looks like a spec but does not parse or name a 2.x or
    /// 3.x version. The rest of the document is not checked.
    fn parse(
        body: String,
        source_url: &str,
        source_kind: &'static str,
        version: Option<String>,
    ) -> Result<Option<Self>> {
        let start = body.trim_start();
        if start.starts_with(['<', '[']) {
            return Ok(None);
        }
        let format = detect_format(&body);
        let parsed = match format {
            SpecFormat::Json => serde_json::from_str::<Version>(&body).map_err(eyre::Report::from),
            SpecFormat::Yaml => serde_yaml::from_str::<Version>(&body).map_err(eyre::Report::from),
        };
        let declared = match parsed {
            Ok(keys) => keys.openapi.or(keys.swagger),
            Err(e) if has_version_key(&body) => {
                return Err(e.wrap_err(format!("{source_url} is a malformed OpenAPI document")));
            }
            Err(_) => None,
        };
        let supported = match declared {
            None => return Ok(None),
            Some(serde_yaml::Value::String(v)) => v.starts_with("2.") || v.starts_with("3."),
            Some(serde_yaml::Value::Number(v)) => matches!(v.as_f64(), Some(2.0..4.0)),
            Some(_) => false,
        };
        if !supported {
            bail!("{source_url} names no OpenAPI 2.x or 3.x version");
        }
        Ok(Some(Self {
            body,
            format,
            source_url: source_url.to_string(),
            source_kind,
            version,
        }))
    }
}

/// Whether text that does not parse has an `openapi` or `swagger` key.
fn has_version_key(body: &str) -> bool {
    let packed: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    ["openapi", "swagger"].iter().any(|key| {
        packed.contains(&format!("\"{key}\":"))
            || body
                .lines()
                .any(|line| line.starts_with(&format!("{key}:")))
    })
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

type Find = fn(&str) -> Result<Option<SpecHit>>;

/// Every source that was searched answered, and none has a spec. A source that
/// was skipped is named, since it may have one.
#[derive(Debug)]
pub struct NotFound {
    name: String,
    searched: Vec<&'static str>,
    github_skipped: bool,
}

impl std::error::Error for NotFound {}

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { name, searched, .. } = self;
        let skipped = match self.github_skipped {
            true => "; github was not searched (needs GITHUB_TOKEN)",
            false => "",
        };
        write!(
            f,
            "no spec found for `{name}` in {}{skipped}.\n\n\
             If you know the spec's URL, retry with --from-url:\n\n  \
             aomi-openapi gen-specs {name} --from-url https://example.com/openapi.json\n\n\
             Otherwise, draft one from docs via the `aomi-package` skill in Claude Code:\n\n  \
             /aomi-package draft OpenAPI for {name} <docs-url>\n\n\
             The skill will produce packages/{name}/openapi.yaml from the name's docs.",
            searched.join(", ")
        )
    }
}

fn cascade(name: &str, source: Source, from_url: Option<&str>) -> Result<SpecHit> {
    if let Some(url) = from_url {
        return well_known::fetch(url);
    }
    // Unauthenticated code search is refused, so a search of every source goes
    // without it; asking for github alone reports the missing token.
    let github_skipped = source == Source::All && std::env::var_os("GITHUB_TOKEN").is_none();
    if github_skipped {
        println!("  github: GITHUB_TOKEN not set, skipping (code search needs auth)");
    }
    let sources: Vec<(&'static str, Find)> = [
        (Source::WellKnown, "well-known", well_known::find as Find),
        (Source::ApisGuru, "apis-guru", apis_guru::find),
        (Source::Github, "github", github::find),
    ]
    .into_iter()
    .filter(|(kind, ..)| match source {
        Source::All => *kind != Source::Github || !github_skipped,
        one => *kind == one,
    })
    .map(|(_, label, find)| (label, find))
    .collect();
    search(name, &sources, github_skipped)
}

/// The first spec the sources find. When none has one, the error is
/// [`NotFound`] only if every source answered.
fn search(name: &str, sources: &[(&'static str, Find)], github_skipped: bool) -> Result<SpecHit> {
    let mut failed = Vec::new();
    for (label, find) in sources {
        match find(name) {
            Ok(Some(hit)) => return Ok(hit),
            Ok(None) => println!("  {label}: no match"),
            Err(e) => {
                println!("  {label}: error: {e:#}");
                failed.push(format!("{label}: {e:#}"));
            }
        }
    }
    if !failed.is_empty() {
        bail!(
            "could not tell whether `{name}` has a spec: {}",
            failed.join("; ")
        );
    }
    Err(NotFound {
        name: name.to_string(),
        searched: sources.iter().map(|(label, _)| *label).collect(),
        github_skipped,
    }
    .into())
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

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Find = |_| Ok(None);
    const FAILS: Find = |_| bail!("timed out");
    const FINDS: Find = |_| {
        Ok(Some(SpecHit {
            body: "openapi: 3.0.3".into(),
            format: SpecFormat::Yaml,
            source_url: "http://spec.test".into(),
            source_kind: "apis-guru",
            version: None,
        }))
    };

    fn parse(body: &str) -> Result<Option<SpecHit>> {
        SpecHit::parse(body.into(), "http://spec.test", "well-known", None)
    }

    #[test]
    fn a_candidate_names_a_version_at_its_top_level() {
        for body in [
            "openapi: 3.0.3\npaths: {}",
            "swagger: 2.0",
            r#"{"components":{},"openapi":"3.1.0"}"#,
            r#"{"swagger":"2.0"}"#,
        ] {
            assert!(parse(body).unwrap().is_some(), "{body}");
        }
        for body in [
            "",
            "openapi",
            "just: a config",
            "see the openapi: docs: here",
            r#"{"message":"openapi"}"#,
            r#"{"links":{"openapi":"/spec.json"}}"#,
            r#"["3.0.3"]"#,
            r#"<script>x = {"openapi": "3.0.3"}</script>"#,
        ] {
            assert!(parse(body).unwrap().is_none(), "{body}");
        }
        for body in [
            "openapi: [3.0.3",
            "openapi: [3.0.3]",
            "openapi: latest",
            "openapi: null",
            "openapi:",
            r#"{"openapi":null}"#,
            r#"{"swagger":null}"#,
            r#"{"openapi": "3.0.3", "paths": {"#,
        ] {
            assert!(parse(body).is_err(), "{body}");
        }
    }

    #[test]
    fn not_found_needs_an_answer_from_every_source() {
        let missing = search("demo", &[("a", NONE), ("b", NONE)], true).unwrap_err();
        assert!(missing.is::<NotFound>());
        assert!(missing.to_string().contains("github was not searched"));

        let unsure = search("demo", &[("a", FAILS), ("b", NONE)], false).unwrap_err();
        assert!(!unsure.is::<NotFound>());
        assert!(unsure.to_string().contains("a: timed out"));

        assert!(search("demo", &[("a", FAILS), ("b", FINDS)], false).is_ok());
    }
}
