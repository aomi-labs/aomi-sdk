//! Both hosted drafts and local packages release the very bytes checked here.
use std::io::Write;
use std::path::{Path, PathBuf};

use aomi_sandbox::Sandbox;
use aomi_spec::{Bundle, EvaluatorIds};
use serde_json::{Value, json};

use crate::{Refusal, built_by, compile, draft, fixtures};

#[derive(clap::Args)]
#[command(group = clap::ArgGroup::new("source").required(true).args(["dir", "draft"]))]
pub struct Build {
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Read a hosted draft from standard input.
    #[arg(long, value_parser = ["-"], conflicts_with_all = ["wasm", "no_build", "pack_only", "test_only"])]
    draft: Option<String>,
    #[arg(
        long,
        required_unless_present = "test_only",
        conflicts_with = "test_only"
    )]
    out: Option<PathBuf>,
    #[arg(long)]
    wasm: Option<PathBuf>,
    #[arg(long)]
    no_build: bool,
    #[arg(long)]
    offline: bool,
    /// Validate and save the bundle without running fixtures.
    #[arg(long, conflicts_with = "test_only")]
    pack_only: bool,
    /// Return the standalone fixture report without saving a bundle.
    #[arg(long)]
    test_only: bool,
    #[arg(long = "case", requires = "test_only")]
    cases: Vec<String>,
}

impl Build {
    pub async fn run(self) -> Value {
        let mut phase = "build";
        let standalone = self.test_only;
        self.execute(&mut phase).await.unwrap_or_else(|e| {
            let mut error = json!({"code":e.code, "message":e.message});
            if !standalone {
                error["phase"] = json!(phase);
            }
            json!({"error":error})
        })
    }

    async fn execute(self, phase: &mut &'static str) -> Result<Value, Refusal> {
        let scratch;
        let folder = if let Some(dir) = self.dir {
            dir
        } else {
            scratch = tempfile::tempdir().map_err(|e| Refusal::new("io", e.to_string()))?;
            let input = std::io::read_to_string(std::io::stdin())
                .map_err(|e| Refusal::new("io", e.to_string()))?;
            let package = draft::prepare(&input, scratch.path())?;
            // Validate both manifests before invoking Cargo. Doctor also packs
            // an unbuilt package, which would duplicate the release pass here.
            aomi_spec::RootManifest::parse(&crate::read_manifest(scratch.path())?.1)?;
            aomi_spec::PackageManifest::parse(&crate::read_manifest(&package)?.1)?;
            package
        };
        let wasm = compile::component(
            &folder,
            self.wasm,
            self.no_build,
            self.offline || self.draft.is_some(),
            self.draft.is_some(),
        )?;
        *phase = "pack";
        let bundle = Bundle::pack(&folder, wasm.as_deref(), &EvaluatorIds, &built_by())?;
        *phase = "check";
        let tests = if self.pack_only {
            let sandbox =
                Sandbox::local_only().map_err(|e| Refusal::new("sandbox", e.to_string()))?;
            bundle
                .check(&sandbox, "local", &aomi_spec::TokenRegistry::default())
                .await?;
            None
        } else {
            let mut report = fixtures::run_bundle(&folder, &bundle, &self.cases).await?;
            if self.test_only {
                return Ok(report);
            }
            if report.get("error").is_some() {
                report["error"]["phase"] = json!("check");
                return Ok(report);
            }

            if self.draft.is_some() && wasm.is_some() && report["passed"] != 1 {
                return Err(Refusal::new(
                    "fixture_invalid",
                    "a Rust draft requires one passing fixture",
                ));
            }
            Some(report)
        };
        let out = self.out.expect("clap requires --out unless testing");
        *phase = "pack";
        let mut file = tempfile::NamedTempFile::new_in(out.parent().unwrap_or(Path::new(".")))
            .map_err(|e| Refusal::io(&out, e))?;
        file.write_all(bundle.bytes())
            .map_err(|e| Refusal::io(&out, e))?;
        file.persist(&out).map_err(|e| Refusal::io(&out, e.error))?;
        let mut result = packed(&bundle, &out);
        if let Some(report) = tests {
            result["tests"] = report;
        }
        Ok(result)
    }
}

pub fn packed(bundle: &Bundle, out: &Path) -> Value {
    let manifest = bundle.manifest();
    json!({
        "package": manifest.config.package.name,
        "version": manifest.version.as_ref().map(ToString::to_string),
        "engine": manifest.engine_text,
        "digest": bundle.digest(),
        "size": bundle.bytes().len(),
        "provenance": bundle.provenance(),
        "out": out,
    })
}
