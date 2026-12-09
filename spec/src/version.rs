//! Package versions and the `aomi:package` interface versions a release
//! works with (sdk/wit/CONTRACT.md §8, §14, §15).
//!
//! - [`interfaces`] reads the `aomi:package/*@x.y.z` imports of a component,
//!   [`sdk_version`] the SDK mark `aomi_sdk::package!` leaves in it.
//! - [`served`] says whether this host links an interface version, and
//!   [`check_engine`] holds a package's `[package] engine` against what its
//!   component imports and what this host serves; [`check_stored`] is the
//!   same check on a stored release row.
//! - [`resolve`] picks the release a semver range runs.

use std::fmt;

use aomi_sandbox::SERVED;
use semver::{Comparator, Version, VersionReq};

use crate::{RejectionCode, ReleaseRejection};

/// The WIT package every Aomi package imports from.
pub const PACKAGE: &str = "aomi:package";

/// One imported `aomi:package` interface, e.g. `chain` at 1.0.0.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Interface {
    pub name: String,
    pub version: Version,
}

impl Interface {
    /// `aomi:package/chain@1.0.0`.
    pub fn id(&self) -> String {
        format!("{PACKAGE}/{}@{}", self.name, self.version)
    }

    /// Reads an [`Interface::id`]; `None` for anything else.
    pub fn parse(id: &str) -> Option<Self> {
        let (name, version) = id
            .strip_prefix(PACKAGE)?
            .strip_prefix('/')?
            .split_once('@')?;
        Some(Self {
            name: name.to_owned(),
            version: Version::parse(version).ok()?,
        })
    }
}

impl fmt::Display for Interface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.id())
    }
}

/// The `aomi:package/*` imports of a component, sorted by id, read from its
/// top-level import section only: the core modules nested in it (the WASI
/// adapter) are skipped. An interface the code never calls is not imported,
/// so the set varies per package; `types` is in every one.
pub fn interfaces(wasm: &[u8]) -> Result<Vec<Interface>, ReleaseRejection> {
    use wasmparser::{Encoding, Parser, Payload};

    let not_a_component = |e: &dyn fmt::Display| {
        ReleaseRejection::new(
            RejectionCode::NotAComponent,
            format!("not a WebAssembly component: {e}"),
        )
    };
    let mut depth = 0i32;
    let mut found = Vec::new();
    for payload in Parser::new(0).parse_all(wasm) {
        let payload = payload.map_err(|e| not_a_component(&e))?;
        match payload {
            Payload::Version { encoding, .. } if depth == 0 && encoding != Encoding::Component => {
                return Err(not_a_component(&"a core module"));
            }
            Payload::ModuleSection { .. } | Payload::ComponentSection { .. } => depth += 1,
            Payload::End(_) => depth -= 1,
            Payload::ComponentImportSection(reader) if depth == 0 => {
                for import in reader {
                    let import = import.map_err(|e| not_a_component(&e))?;
                    let name = import.name.full_name();
                    let Some(rest) = name.strip_prefix(PACKAGE).and_then(|r| r.strip_prefix('/'))
                    else {
                        continue;
                    };
                    let interface = Interface::parse(&name).ok_or_else(|| {
                        ReleaseRejection::new(
                            RejectionCode::NotAComponent,
                            format!("the component imports {PACKAGE}/{rest} without a version"),
                        )
                    })?;
                    found.push(interface);
                }
            }
            _ => {}
        }
    }
    if found.is_empty() {
        return Err(ReleaseRejection::new(
            RejectionCode::NotAComponent,
            format!("the component imports no {PACKAGE} interface"),
        ));
    }
    found.sort_by_key(Interface::id);
    found.dedup();
    Ok(found)
}

/// The SDK mark `aomi_sdk::package!` puts in a component.
const SDK_MARK: &[u8] = b"aomi-sdk-version:";

/// The `aomi-sdk` version a component was built with, from its SDK mark;
/// `None` for a component built before the mark (or without the SDK).
pub fn sdk_version(wasm: &[u8]) -> Result<Option<Version>, ReleaseRejection> {
    let invalid =
        |message: String| ReleaseRejection::new(RejectionCode::ProvenanceInvalid, message);
    let mut found: Option<Version> = None;
    for (at, _) in (wasm.windows(SDK_MARK.len()).enumerate()).filter(|(_, w)| *w == SDK_MARK) {
        let rest = &wasm[at + SDK_MARK.len()..];
        // The version and its `;`, within 33 bytes.
        let window = &rest[..rest.len().min(33)];
        let text = (window.iter().position(|b| *b == b';'))
            .and_then(|end| std::str::from_utf8(&window[..end]).ok())
            .ok_or_else(|| invalid("the component's SDK mark is not a version".into()))?;
        let version = Version::parse(text).map_err(|_| {
            invalid(format!(
                "the component's SDK mark {text:?} is not a version"
            ))
        })?;
        match &found {
            Some(other) if *other != version => {
                return Err(invalid("the component carries two SDK versions".into()));
            }
            _ => found = Some(version),
        }
    }
    Ok(found)
}

/// [`SERVED`] parsed.
fn served_versions() -> impl Iterator<Item = Version> {
    SERVED
        .iter()
        .map(|v| Version::parse(v).expect("SERVED holds versions"))
}

/// [`SERVED`] as messages show it: `1.2.0` (or `1.2.0, 2.0.0`).
pub fn served_text() -> String {
    SERVED.join(", ")
}

/// Whether this host links `version`: a served entry of the same major at
/// or above it. A pre-release is never served.
pub fn served(version: &Version) -> bool {
    version.pre.is_empty()
        && served_versions().any(|served| served.major == version.major && *version <= served)
}

/// Versions among which is the lowest version `engine` admits within any
/// major or minor: its comparators' bounds and the next version after each
/// (none past a component's largest value).
fn candidates(engine: &VersionReq) -> impl Iterator<Item = Version> + '_ {
    engine.comparators.iter().flat_map(|c: &Comparator| {
        let (minor, patch) = (c.minor.unwrap_or(0), c.patch.unwrap_or(0));
        [
            Some(Version::new(c.major, minor, patch)),
            patch
                .checked_add(1)
                .map(|p| Version::new(c.major, minor, p)),
            minor.checked_add(1).map(|m| Version::new(c.major, m, 0)),
            c.major.checked_add(1).map(|m| Version::new(m, 0, 0)),
        ]
        .into_iter()
        .flatten()
    })
}

/// Whether `engine` admits some version of a major this host serves.
fn admits_a_served_major(engine: &VersionReq) -> bool {
    let majors: Vec<u64> = served_versions().map(|v| v.major).collect();
    let tried = (majors.iter().map(|m| Version::new(*m, 0, 0))).chain(candidates(engine));
    tried
        .filter(|v| majors.contains(&v.major))
        .any(|v| engine.matches(&v))
}

/// Whether `engine` admits a version of `version`'s major below it: a host
/// of that older minor could run the release.
pub(crate) fn admits_below(engine: &VersionReq, version: &Version) -> bool {
    let floor = Version::new(version.major, 0, 0);
    (std::iter::once(floor.clone()).chain(candidates(engine)))
        .filter(|v| *v >= floor && v < version)
        .any(|v| engine.matches(&v))
}

/// The check a release meets at pack, at publish and at load: `engine`
/// admits a version of a served major (`engine_unsupported`), every import
/// is within `engine` (`engine_mismatch`) and served
/// (`engine_unsupported`). A text-only package imports nothing.
pub fn check_engine(
    engine: &VersionReq,
    engine_text: &str,
    imports: &[Interface],
) -> Result<(), ReleaseRejection> {
    let unsupported =
        |message: String| ReleaseRejection::new(RejectionCode::EngineUnsupported, message);
    if !admits_a_served_major(engine) {
        return Err(unsupported(format!(
            "engine {engine_text}: this host serves {PACKAGE} {}",
            served_text()
        )));
    }
    if let Some(import) = imports.iter().find(|i| !engine.matches(&i.version)) {
        return Err(ReleaseRejection::new(
            RejectionCode::EngineMismatch,
            format!(
                "the component imports {}, which engine {engine_text} does not allow",
                import.id()
            ),
        ));
    }
    match imports.iter().find(|i| !served(&i.version)) {
        Some(import) => Err(unsupported(format!(
            "the component imports {}; this host serves {PACKAGE} {}",
            import.id(),
            served_text()
        ))),
        None => Ok(()),
    }
}

/// [`check_engine`] on a stored release row: its `engine` column (`None`
/// for a row from before versioning, read as `^<contract>.0`) and its
/// provenance's `interfaces` (empty without provenance). The runtime runs
/// this before loading a release; a refusal makes the release unavailable,
/// with the message as the reason.
pub fn check_stored(
    engine: Option<&str>,
    contract: u32,
    interfaces: &[String],
) -> Result<(), ReleaseRejection> {
    let text = engine.map_or_else(|| format!("^{contract}.0"), str::to_owned);
    let range = parse_engine(&text)?;
    let imports = interfaces
        .iter()
        .map(|id| {
            Interface::parse(id).ok_or_else(|| {
                ReleaseRejection::new(
                    RejectionCode::ProvenanceInvalid,
                    format!(
                        "provenance lists {id:?}, which is not {PACKAGE}/<interface>@<version>"
                    ),
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    check_engine(&range, &text, &imports)
}

/// `[package] version`: semver, build metadata refused.
pub fn parse_version(text: &str) -> Result<Version, ReleaseRejection> {
    let invalid = |message: String| ReleaseRejection::new(RejectionCode::VersionInvalid, message);
    let version = Version::parse(text.trim()).map_err(|_| {
        invalid(format!(
            "[package] version \"{text}\" is not a semver version such as \"1.4.0\""
        ))
    })?;
    if !version.build.is_empty() {
        return Err(invalid(format!(
            "[package] version \"{text}\": build metadata (+…) is not allowed"
        )));
    }
    Ok(version)
}

/// `[package] engine`: a Cargo version range (`^1.0`, `~1.2`, `>=1.0, <2`;
/// a bare `1.0` means `^1.0`).
pub fn parse_engine(text: &str) -> Result<VersionReq, ReleaseRejection> {
    VersionReq::parse(text.trim()).map_err(|_| {
        ReleaseRejection::new(
            RejectionCode::EngineInvalid,
            format!("[package] engine \"{text}\" is not a version range such as \"^1.0\""),
        )
    })
}

/// The default range an agent stores for a package written without one,
/// from the release it resolves to when the agent is published: `^<major>`
/// from 1.0.0, `^0.<minor>` below, `=0.0.<patch>` for a real 0.0.z, and `*`
/// for a release from before versioning (`versioned` false).
pub fn default_range(live: &Version, versioned: bool) -> String {
    match (versioned, live.major, live.minor) {
        (false, ..) => "*".to_owned(),
        (true, 0, 0) => format!("={live}"),
        (true, 0, minor) => format!("^0.{minor}"),
        (true, major, _) => format!("^{major}"),
    }
}

/// One release a range may run.
#[derive(Clone, Debug)]
pub struct Candidate<'a, T> {
    /// The internal release number.
    pub number: i32,
    pub version: Version,
    pub verified: bool,
    pub row: &'a T,
}

/// The release `range` runs: `live` when it matches (and is verified when
/// `verified_only`); else the highest version among `promoted` that does;
/// else none. `promoted` are the releases that have been live at least
/// once: publishing alone never puts a release in reach of a range. A
/// pre-release matches only a range that names a pre-release.
pub fn resolve<'c, 'a, T>(
    range: &VersionReq,
    live: Option<&'c Candidate<'a, T>>,
    promoted: &'c [Candidate<'a, T>],
    verified_only: bool,
) -> Option<&'c Candidate<'a, T>> {
    let fits = |c: &Candidate<'a, T>| range.matches(&c.version) && (c.verified || !verified_only);
    if let Some(live) = live.filter(|live| fits(live)) {
        return Some(live);
    }
    promoted
        .iter()
        .filter(|c| fits(c))
        .max_by(|a, b| a.version.cmp(&b.version).then(a.number.cmp(&b.number)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../sandbox/tests/fixtures/");
        std::fs::read(format!("{dir}{name}")).unwrap()
    }

    fn ids(wasm: &[u8]) -> Vec<String> {
        interfaces(wasm)
            .unwrap()
            .iter()
            .map(Interface::id)
            .collect()
    }

    #[test]
    fn reads_the_top_level_aomi_package_imports() {
        assert_eq!(
            ids(&fixture("hello_reader.wasm")),
            ["aomi:package/types@1.0.0"]
        );
        assert_eq!(
            ids(&fixture("abuse-contract2.wasm")),
            [
                "aomi:package/chain@1.0.0",
                "aomi:package/secrets@1.0.0",
                "aomi:package/types@1.0.0"
            ]
        );
    }

    #[test]
    fn a_core_module_or_garbage_is_not_a_component() {
        // The smallest core module: magic and version 1.
        let core = b"\0asm\x01\0\0\0";
        let refused = interfaces(core).unwrap_err();
        assert_eq!(refused.code, RejectionCode::NotAComponent);
        assert_eq!(
            refused.message,
            "not a WebAssembly component: a core module"
        );
        let refused = interfaces(b"[package]\nname = \"x\"\n").unwrap_err();
        assert_eq!(refused.code, RejectionCode::NotAComponent);
        assert!(refused.message.starts_with("not a WebAssembly component: "));
        // An empty component imports nothing.
        let empty = b"\0asm\x0d\0\x01\0";
        let refused = interfaces(empty).unwrap_err();
        assert_eq!(
            refused.message,
            "the component imports no aomi:package interface"
        );
    }

    #[test]
    fn the_sdk_mark() {
        assert_eq!(sdk_version(b"no mark here").unwrap(), None);
        let one = b"..aomi-sdk-version:8.0.0;..aomi-sdk-version:8.0.0;";
        assert_eq!(sdk_version(one).unwrap(), Some(Version::new(8, 0, 0)));
        let two = b"aomi-sdk-version:8.0.0;aomi-sdk-version:8.1.0;";
        let refused = sdk_version(two).unwrap_err();
        assert_eq!(refused.code, RejectionCode::ProvenanceInvalid);
        assert_eq!(refused.message, "the component carries two SDK versions");
        assert!(sdk_version(b"aomi-sdk-version:not a version at all and long;").is_err());
        assert!(sdk_version(b"aomi-sdk-version:8.0.0").is_err());
    }

    #[test]
    fn ranges_below_a_minor_are_found() {
        let below =
            |range: &str| admits_below(&parse_engine(range).unwrap(), &Version::new(1, 1, 0));
        for range in [
            "^1.0",
            "^1.0.1",
            "~1.0.3",
            ">=1.0.5, <1.0.6",
            "=1.0.7",
            ">1.0.3",
            "*",
            ">=0.9",
        ] {
            assert!(below(range), "{range}");
        }
        for range in ["^1.1", ">=1.1.0", "~1.2", ">1.0", "^2.0", "=1.1.0"] {
            assert!(!below(range), "{range}");
        }
        // A bound at a component's largest value has no next version.
        assert!(below(">=1.0.18446744073709551615"));
        assert!(!below(">=1.1, <=1.18446744073709551615.0"));
        assert!(!below(">=18446744073709551615.0.0"));
    }

    #[test]
    fn served_versions_are_the_hosts_majors_at_or_below_their_entry() {
        assert!(served(&Version::new(1, 0, 0)));
        assert!(served(&Version::new(1, 1, 0)));
        assert!(served(&Version::new(1, 2, 0)));
        assert!(!served(&Version::new(1, 3, 0)));
        assert!(!served(&Version::new(2, 0, 0)));
        assert!(!served(&Version::new(0, 9, 0)));
        assert!(!served(&Version::parse("1.0.0-rc.1").unwrap()));
    }

    #[test]
    fn engine_checks() {
        let hello = interfaces(&fixture("hello_reader.wasm")).unwrap();
        let check = |engine: &str, imports: &[Interface]| {
            check_engine(&parse_engine(engine).unwrap(), engine, imports)
        };
        assert_eq!(check("^1.0", &hello), Ok(()));
        assert_eq!(check("1.0", &hello), Ok(()));
        assert_eq!(check(">=1.0, <2", &hello), Ok(()));
        assert_eq!(check("*", &hello), Ok(()));

        let refused = check("^1.1", &hello).unwrap_err();
        assert_eq!(refused.code, RejectionCode::EngineMismatch);
        assert_eq!(
            refused.message,
            "the component imports aomi:package/types@1.0.0, which engine ^1.1 does not allow"
        );
        let refused = check("^2.0", &hello).unwrap_err();
        assert_eq!(refused.code, RejectionCode::EngineUnsupported);
        assert_eq!(
            refused.message,
            "engine ^2.0: this host serves aomi:package 1.2.0"
        );
        // Text-only: only the engine itself.
        assert_eq!(check("^1.0", &[]), Ok(()));
        assert_eq!(check("^1.1", &[]), Ok(()));
        let refused = check("^2.0", &[]).unwrap_err();
        assert_eq!(refused.code, RejectionCode::EngineUnsupported);
        assert_eq!(check(">1.0.0, <2", &[]), Ok(()));
        assert!(check("<1.0.0", &[]).is_err());
        // A component built against a newer minor than this host links.
        let newer = [Interface::parse("aomi:package/chain@1.3.0").unwrap()];
        let refused = check("^1.0", &newer).unwrap_err();
        assert_eq!(refused.code, RejectionCode::EngineUnsupported);
        assert_eq!(
            refused.message,
            "the component imports aomi:package/chain@1.3.0; this host serves aomi:package 1.2.0"
        );
    }

    #[test]
    fn a_stored_row_is_checked_from_its_columns() {
        assert_eq!(check_stored(None, 1, &[]), Ok(()));
        let types = ["aomi:package/types@1.0.0".to_owned()];
        assert_eq!(check_stored(Some("^1.0"), 1, &types), Ok(()));
        let refused = check_stored(Some("^2.0"), 1, &types).unwrap_err();
        assert_eq!(
            refused.message,
            "engine ^2.0: this host serves aomi:package 1.2.0"
        );
        assert_eq!(
            check_stored(None, 2, &[]).unwrap_err().code,
            RejectionCode::EngineUnsupported
        );
        let newer = ["aomi:package/chain@1.3.0".to_owned()];
        assert_eq!(
            check_stored(Some("^1.0"), 1, &newer).unwrap_err().code,
            RejectionCode::EngineUnsupported
        );
    }

    #[test]
    fn versions_and_engines_parse() {
        assert_eq!(parse_version("1.4.0").unwrap(), Version::new(1, 4, 0));
        assert!(parse_version("1.4.0-beta.1").is_ok());
        let refused = parse_version("1.4").unwrap_err();
        assert_eq!(refused.code, RejectionCode::VersionInvalid);
        assert_eq!(
            refused.message,
            "[package] version \"1.4\" is not a semver version such as \"1.4.0\""
        );
        let refused = parse_version("1.4.0+build.5").unwrap_err();
        assert_eq!(
            refused.message,
            "[package] version \"1.4.0+build.5\": build metadata (+…) is not allowed"
        );
        let refused = parse_engine("one").unwrap_err();
        assert_eq!(refused.code, RejectionCode::EngineInvalid);
        assert_eq!(
            refused.message,
            "[package] engine \"one\" is not a version range such as \"^1.0\""
        );
        assert_eq!(parse_engine("1.0").unwrap(), parse_engine("^1.0").unwrap());
    }

    #[test]
    fn default_ranges() {
        let v = |s: &str| Version::parse(s).unwrap();
        assert_eq!(default_range(&v("1.4.2"), true), "^1");
        assert_eq!(default_range(&v("2.0.0"), true), "^2");
        assert_eq!(default_range(&v("0.4.1"), true), "^0.4");
        assert_eq!(default_range(&v("0.0.3"), true), "=0.0.3");
        assert_eq!(default_range(&v("0.0.3"), false), "*");
        let exact = VersionReq::parse(&default_range(&v("0.0.3"), true)).unwrap();
        assert_eq!(exact.comparators[0].op, semver::Op::Exact);
    }

    #[test]
    fn resolving_a_range() {
        let rows = ["1.0.0", "1.4.0", "1.9.0", "2.0.0", "1.5.0-beta.1"];
        let candidate = |number: i32, verified: bool| Candidate {
            number,
            version: Version::parse(rows[number as usize - 1]).unwrap(),
            verified,
            row: &rows[number as usize - 1],
        };
        let req = |s: &str| VersionReq::parse(s).unwrap();
        // 1.9.0 (3) was published but never promoted.
        let promoted = [
            candidate(1, true),
            candidate(2, false),
            candidate(4, true),
            candidate(5, true),
        ];
        let live = candidate(4, true);
        let number = |c: Option<&Candidate<'_, &str>>| c.map(|c| c.number);

        assert_eq!(
            number(resolve(&req("^2"), Some(&live), &promoted, false)),
            Some(4)
        );
        assert_eq!(
            number(resolve(&req("^1"), Some(&live), &promoted, false)),
            Some(2)
        );
        assert_eq!(
            number(resolve(&req("^1"), Some(&live), &promoted, true)),
            Some(1)
        );
        assert_eq!(
            number(resolve(&req("^1.4"), None, &promoted, false)),
            Some(2)
        );
        assert_eq!(
            number(resolve(&req("*"), Some(&live), &promoted, false)),
            Some(4)
        );
        assert_eq!(number(resolve(&req("*"), None, &promoted, false)), Some(4));
        assert_eq!(
            number(resolve(&req("^3"), Some(&live), &promoted, false)),
            None
        );
        assert_eq!(
            number(resolve(&req("^1.6"), Some(&live), &promoted, false)),
            None
        );
        // A pre-release only for a range that names one.
        assert_eq!(
            number(resolve(&req("^1.5.0-beta.1"), None, &promoted, false)),
            Some(5)
        );
        assert_eq!(number(resolve(&req("^1.5"), None, &promoted, false)), None);
    }
}
