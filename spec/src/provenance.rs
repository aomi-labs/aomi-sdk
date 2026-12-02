//! `provenance.json`: what built a release, a member the packer generates
//! (sdk/wit/CONTRACT.md §14). Written as RFC 8785 JSON with no timestamps,
//! so the same inputs give the same bytes and the same digest.

use serde::{Deserialize, Serialize};

use crate::version::{Interface, check_engine, interfaces, sdk_version};
use crate::{PackageManifest, RejectionCode, ReleaseRejection};

/// The bundle member.
pub const PROVENANCE: &str = "provenance.json";
/// The canonical tar layout and member rules this packer writes.
pub const BUNDLE_FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub bundle_format: u32,
    /// The version of the tool that packed it (`aomi-build-core`'s, "8.0.0").
    pub build_core: String,
    /// The source revision of that tool, when it was built with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_core_rev: Option<String>,
    /// The `aomi-sdk` version from the component's SDK mark; `None` for a
    /// text-only package or a component without the mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdk: Option<String>,
    /// The `aomi:package` interfaces the component imports, as sorted
    /// [`Interface::id`]s; empty for a text-only package.
    pub interfaces: Vec<String>,
}

/// Who packs a bundle: written into its [`Provenance`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltBy {
    pub build_core: String,
    pub build_core_rev: Option<String>,
}

impl BuiltBy {
    /// `aomi-spec` itself, with no revision: for callers that are not
    /// `aomi-build-core`, such as tests.
    pub fn spec() -> Self {
        Self {
            build_core: env!("CARGO_PKG_VERSION").to_owned(),
            build_core_rev: None,
        }
    }
}

impl Provenance {
    /// What the component says of itself: its imports and SDK mark, held
    /// against the manifest's `engine` (`None` for a text-only package).
    pub(crate) fn of(
        manifest: &PackageManifest,
        wasm: Option<&[u8]>,
        built_by: &BuiltBy,
    ) -> Result<Self, ReleaseRejection> {
        let (imports, sdk) = component(wasm)?;
        check_engine(&manifest.engine, &manifest.engine_text, &imports)?;
        Ok(Self {
            bundle_format: BUNDLE_FORMAT,
            build_core: built_by.build_core.clone(),
            build_core_rev: built_by.build_core_rev.clone(),
            sdk: sdk.map(|v| v.to_string()),
            interfaces: imports.iter().map(Interface::id).collect(),
        })
    }

    /// The member's bytes: canonical JSON.
    pub fn bytes(&self) -> Vec<u8> {
        serde_json_canonicalizer::to_vec(self).expect("provenance serializes")
    }

    /// Reads the member; it must be canonical, as the packer writes it.
    pub(crate) fn read(bytes: &[u8]) -> Result<Self, ReleaseRejection> {
        let provenance: Self =
            serde_json::from_slice(bytes).map_err(|e| invalid(format!("{PROVENANCE}: {e}")))?;
        if provenance.bytes() != bytes {
            return Err(invalid(format!(
                "{PROVENANCE} is not canonical JSON; pack it again"
            )));
        }
        Ok(provenance)
    }

    /// The release check: this provenance names what the component imports
    /// and carries, in a bundle format this host reads.
    pub(crate) fn matches(&self, wasm: Option<&[u8]>) -> Result<(), ReleaseRejection> {
        if self.bundle_format != BUNDLE_FORMAT {
            return Err(invalid(format!(
                "{PROVENANCE}: bundle format {}; this host reads {BUNDLE_FORMAT}",
                self.bundle_format
            )));
        }
        let (imports, sdk) = component(wasm)?;
        let actual: Vec<String> = imports.iter().map(Interface::id).collect();
        if self.interfaces != actual {
            return Err(invalid(format!(
                "{PROVENANCE} lists {}; the component imports {}",
                list(&self.interfaces),
                list(&actual)
            )));
        }
        let sdk = sdk.map(|v| v.to_string());
        if self.sdk != sdk {
            let name = |sdk: &Option<String>| match sdk {
                Some(version) => format!("SDK {version}"),
                None => "no SDK version".to_owned(),
            };
            return Err(invalid(format!(
                "{PROVENANCE} lists {}; the component carries {}",
                name(&self.sdk),
                name(&sdk)
            )));
        }
        Ok(())
    }
}

/// The imports and SDK version of a component; none for a text-only package.
fn component(
    wasm: Option<&[u8]>,
) -> Result<(Vec<Interface>, Option<semver::Version>), ReleaseRejection> {
    match wasm {
        Some(wasm) => Ok((interfaces(wasm)?, sdk_version(wasm)?)),
        None => Ok((Vec::new(), None)),
    }
}

fn list(ids: &[String]) -> String {
    match ids {
        [] => "no interfaces".to_owned(),
        ids => ids.join(", "),
    }
}

pub(crate) fn invalid(message: String) -> ReleaseRejection {
    ReleaseRejection::new(RejectionCode::ProvenanceInvalid, message)
}
