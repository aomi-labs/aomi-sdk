//! `migrate`: a 1.x package (an `onchain.toml` beside `aomi.toml`, a token
//! entry, a `[tools.<name>]`, `contracts!()` in its Rust) becomes one
//! `aomi.yaml` whose descriptor is byte-identical, and its Rust gains the
//! Tool consts; the original folder is only read.

use std::path::Path;
use std::process::Command;

use aomi_spec::{BuiltBy, Bundle, LocalCatalogue, TokenEntry};
use serde_json::Value;

const AAVE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../spec/tests/fixtures/aave");
const ICON: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../sandbox/tests/fixtures/icon.svg"
);

fn core(args: &[&str]) -> (Value, bool) {
    let out = Command::new(env!("CARGO_BIN_EXE_aomi-build-core"))
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    (serde_json::from_str(&stdout).unwrap(), out.status.success())
}

const AOMI_TOML: &str = r#"[package]
name = "lend"
display_name = "Lend"
description = "Lend on Aave."
version = "1.2.0"
engine = "^1.1"
onchain = "onchain.toml"
icon = "icon.svg"

[network]
hosts = ["api.example.com", "paced.example.com"]
[[network.pace]]
host = "paced.example.com"
rate = "4/1s"

[capabilities]
transactions = ["evm"]

[tools.rates]
writes = false
icon = "icon.svg"
"#;

const ONCHAIN_TOML: &str = r#"[onchain.pool]
name = "Aave V3 Pool"
address = { base = "0xA238Dd80C259a72e81d7e4664a9801593F98d1c5" }
write = ["supply", "withdraw"]
approval_spender = true

[onchain.pool.check]
supply = { onBehalfOf = "$wallet" }

[onchain.usdc]
address = { base = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913" }
token = "aomi/tokens"

[onchain.ausdc]
address = { base = "0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB" }
token = { symbol = "aBasUSDC", name = "Aave Base USDC", decimals = 6, underlying = "usdc" }
"#;

const LIB: &str = r#"aomi_sdk::contracts!();

pub struct Rates;
impl aomi_sdk::Tool for Rates {
    const NAME: &'static str = "rates";
    const DESCRIPTION: &'static str = "Rates.";
}

aomi_sdk::package!(Rates);
"#;

/// The 1.x package of these tests, written into `dir`.
fn write_package(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("aomi.toml"), AOMI_TOML).unwrap();
    std::fs::write(dir.join("onchain.toml"), ONCHAIN_TOML).unwrap();
    std::fs::create_dir(dir.join("abi")).unwrap();
    std::fs::copy(
        Path::new(AAVE).join("abi/pool.json"),
        dir.join("abi/pool.json"),
    )
    .unwrap();
    std::fs::copy(ICON, dir.join("icon.svg")).unwrap();
    std::fs::create_dir(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), LIB).unwrap();
}

/// A1: `--out` is a new folder outside the package, and `package.onchain`
/// stays inside it; every refusal leaves all files where they were.
#[test]
fn migrate_never_touches_files_outside_its_own_output() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("lend");
    write_package(&dir);
    let p = |path: &Path| path.to_str().unwrap().to_owned();
    // The source itself, a folder inside it, and a populated folder.
    let busy = tmp.path().join("busy");
    std::fs::create_dir(&busy).unwrap();
    std::fs::write(busy.join("keep.txt"), "mine").unwrap();
    for (out, code) in [
        (dir.clone(), "out_exists"),
        (dir.join("converted"), "out_overlaps"),
        (busy.clone(), "out_exists"),
        (tmp.path().to_path_buf(), "out_exists"),
    ] {
        let (refused, ok) = core(&["migrate", &p(&dir), "--out", &p(&out)]);
        assert!(!ok, "{refused}");
        assert_eq!(refused["error"]["code"], code, "{refused}");
    }
    assert_eq!(
        std::fs::read_to_string(busy.join("keep.txt")).unwrap(),
        "mine"
    );
    assert!(dir.join("aomi.toml").exists() && dir.join("onchain.toml").exists());
    assert!(!dir.join("converted").exists());

    // An onchain file outside the package is neither read nor removed.
    let outside = tmp.path().join("outside.toml");
    std::fs::write(&outside, ONCHAIN_TOML).unwrap();
    for name in ["../outside.toml".to_owned(), p(&outside)] {
        let toml = AOMI_TOML.replace("onchain = \"onchain.toml\"", &format!("onchain = {name:?}"));
        std::fs::write(dir.join("aomi.toml"), toml).unwrap();
        let (refused, ok) = core(&["migrate", &p(&dir)]);
        assert!(!ok, "{refused}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("not a file inside the package"),
            "{refused}"
        );
        assert!(outside.exists() && dir.join("aomi.toml").exists());
    }
}

#[test]
fn migrate_converts_a_1x_package_with_an_identical_descriptor() {
    let src = tempfile::tempdir().unwrap();
    let dir = src.path();
    write_package(dir);

    let out = tempfile::tempdir().unwrap();
    let copy = out.path().join("lend");
    let (migrated, ok) = core(&[
        "migrate",
        dir.to_str().unwrap(),
        "--out",
        copy.to_str().unwrap(),
    ]);
    assert!(ok, "{migrated}");
    assert_eq!(migrated["identical"], true, "{migrated}");
    assert!(migrated["descriptor_before"].is_string(), "{migrated}");
    assert!(dir.join("aomi.toml").exists() && !dir.join("aomi.yaml").exists());
    assert!(!copy.join("aomi.toml").exists() && !copy.join("onchain.toml").exists());

    let yaml = std::fs::read_to_string(copy.join("aomi.yaml")).unwrap();
    for part in [
        "  engine: ^2.0\n",
        "  pool:\n    name: \"Aave V3 Pool\"\n    abi: abi/pool.json\n    addresses: { base: \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\n",
        "tokens:\n  ausdc: { symbol: aBasUSDC, name: \"Aave Base USDC\", decimals: 6, underlying: usdc }\n  usdc: aomi/tokens\n",
        "calls:\n  pool:\n    spender: true\n    functions:\n      supply: { onBehalfOf: $wallet }\n      withdraw: {}\n",
        "permissions:\n  http:\n    - api.example.com\n    - { host: paced.example.com, rate: 4/1s }\n  transactions: [evm]\n",
    ] {
        assert!(yaml.contains(part), "{part}\n---\n{yaml}");
    }
    assert!(!yaml.contains("tools"), "{yaml}");

    let lib = std::fs::read_to_string(copy.join("src/lib.rs")).unwrap();
    assert!(!lib.contains("contracts!"), "{lib}");
    assert!(
        lib.contains("    const NAME: &'static str = \"rates\";\n    const WRITES: Option<bool> = Some(false);\n    const ICON: Option<&'static str> = Some(\"icon.svg\");\n"),
        "{lib}"
    );
    // The converted package packs, its tokens kept beside the contracts.
    let bundle = Bundle::pack(&copy, None, &LocalCatalogue, &BuiltBy::spec()).unwrap();
    assert_eq!(bundle.manifest().extras.tokens.len(), 2);
    assert_eq!(bundle.manifest().engine_text, "^2.0");
    // The 1.x token's symbol, name and decimals reach the descriptor the
    // backend loader reads (decimals per chain), the reference stays one.
    let d = bundle.descriptor().unwrap();
    match &d.contracts["ausdc"].token {
        Some(TokenEntry::Own(t)) => {
            assert_eq!(
                (t.symbol.as_str(), t.name.as_str()),
                ("aBasUSDC", "Aave Base USDC")
            );
            assert_eq!(t.decimals.on("base"), Some(6));
        }
        other => panic!("ausdc: {other:?}"),
    }
    assert!(
        matches!(&d.contracts["usdc"].token, Some(TokenEntry::Registry(r)) if r == "aomi/tokens")
    );
    // A converted folder has no aomi.toml left to convert.
    let (refused, ok) = core(&["migrate", copy.to_str().unwrap()]);
    assert!(!ok, "{refused}");
}

/// C5 at the release check: a claim rule no reader reads is refused.
#[test]
fn a_claim_rule_nobody_reads_is_refused_at_the_release_check() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/portfolio/packages");
    let dir = tempfile::tempdir().unwrap();
    for file in ["aomi.yaml", "abi/factory.json", "abi/pair.json"] {
        let to = dir.path().join(file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(examples.join("uniswap-v2").join(file), to).unwrap();
    }
    let (refused, ok) = core(&["check", dir.path().to_str().unwrap()]);
    assert!(!ok, "{refused}");
    assert_eq!(
        refused["error"]["message"],
        "contracts.pair: claimed but no Portfolio reader reads it"
    );
}

/// A6: a 1.x pace entry for a host the allowlist does not name made the old
/// package invalid; migrate refuses it instead of allowing the host, and a
/// valid source keeps exactly its allowlist.
#[test]
fn migrate_never_widens_the_http_allowlist() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("lend");
    write_package(&dir);
    let p = |path: &Path| path.to_str().unwrap().to_owned();
    let widened = AOMI_TOML.replace(
        "[[network.pace]]\nhost = \"paced.example.com\"",
        "[[network.pace]]\nhost = \"paced.example.com\"\nrate = \"4/1s\"\n[[network.pace]]\nhost = \"extra.example.com\"",
    );
    std::fs::write(dir.join("aomi.toml"), &widened).unwrap();
    let (refused, ok) = core(&["migrate", &p(&dir)]);
    assert!(!ok, "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("extra.example.com"),
        "{refused}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("aomi.toml")).unwrap(),
        widened
    );

    std::fs::write(dir.join("aomi.toml"), AOMI_TOML).unwrap();
    let out = tmp.path().join("out");
    let (migrated, ok) = core(&["migrate", &p(&dir), "--out", &p(&out)]);
    assert!(ok, "{migrated}");
    let bundle = Bundle::pack(&out, None, &LocalCatalogue, &BuiltBy::spec()).unwrap();
    assert_eq!(
        bundle.manifest().config.network.hosts,
        ["api.example.com", "paced.example.com"]
    );
}

/// A4: the converted package builds against this SDK: its own pin moves
/// (features kept), an inherited one moves at the workspace root when the
/// project root is migrated, and one outside the migration is refused with
/// what to do, before anything is written.
#[test]
fn migrate_moves_the_aomi_sdk_pin_to_this_sdk() {
    const OLD: &str = "rev = \"703eb58c043bd1a2e989a90f0e450f85e30e2cd4\"";
    let p = |path: &Path| path.to_str().unwrap().to_owned();
    let tmp = tempfile::tempdir().unwrap();

    // Its own pin.
    let dir = tmp.path().join("lend");
    write_package(&dir);
    std::fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"lend\"\nversion = \"0.1.0\"\n\n[dependencies]\naomi-sdk = {{ git = \"https://github.com/aomi-labs/aomi-sdk\", {OLD}, default-features = false, features = [\"evm\"] }}\nserde = \"1\"\n"),
    )
    .unwrap();
    let copy = tmp.path().join("copy");
    let (migrated, ok) = core(&["migrate", &p(&dir), "--out", &p(&copy)]);
    assert!(ok, "{migrated}");
    let cargo = std::fs::read_to_string(copy.join("Cargo.toml")).unwrap();
    let sdk = cargo
        .lines()
        .find(|l| l.starts_with("aomi-sdk = "))
        .unwrap();
    assert!(!sdk.contains(OLD), "{sdk}");
    assert!(
        sdk.contains("git = \"https://github.com/aomi-labs/aomi-sdk\""),
        "{sdk}"
    );
    assert!(
        sdk.contains("default-features = false, features = [\"evm\"]"),
        "{sdk}"
    );
    assert!(cargo.contains("serde = \"1\""), "{cargo}");
    assert!(
        std::fs::read_to_string(dir.join("Cargo.toml"))
            .unwrap()
            .contains(OLD)
    );

    // Inherited from a workspace above the package: refused in place, untouched.
    let ws = tmp.path().join("ws");
    let member = ws.join("packages/lend");
    write_package(&member);
    let root_cargo = format!(
        "[workspace]\nmembers = [\"packages/*\"]\n\n[workspace.dependencies]\naomi-sdk = {{ git = \"https://github.com/aomi-labs/aomi-sdk\", {OLD}, default-features = false }}\naomi-progenitor-client = {{ git = \"https://github.com/aomi-labs/aomi-sdk\", {OLD} }}\n"
    );
    std::fs::write(ws.join("Cargo.toml"), &root_cargo).unwrap();
    let member_cargo = "[package]\nname = \"lend\"\nversion = \"0.1.0\"\n\n[dependencies]\naomi-sdk = { workspace = true, features = [\"evm\"] }\n";
    std::fs::write(member.join("Cargo.toml"), member_cargo).unwrap();
    let (refused, ok) = core(&["migrate", &p(&member)]);
    assert!(!ok, "{refused}");
    assert_eq!(refused["error"]["code"], "sdk_pin", "{refused}");
    let message = refused["error"]["message"].as_str().unwrap();
    assert!(message.contains("migrate the project root"), "{message}");
    assert!(member.join("aomi.toml").exists() && !member.join("aomi.yaml").exists());
    assert_eq!(
        std::fs::read_to_string(ws.join("Cargo.toml")).unwrap(),
        root_cargo
    );

    // The project root migrated: the workspace pin moves, the member keeps
    // inheriting with its features.
    std::fs::write(
        ws.join("aomi.toml"),
        "[project]\npublisher = \"alice\"\n\n[[packages]]\npath = \"packages/lend\"\n",
    )
    .unwrap();
    let (migrated, ok) = core(&["migrate", &p(&ws)]);
    assert!(ok, "{migrated}");
    assert!(
        migrated["packages"][0]["result"]["failure"].is_null(),
        "{migrated}"
    );
    let root = std::fs::read_to_string(ws.join("Cargo.toml")).unwrap();
    assert!(
        !root.contains(OLD) && root.contains("default-features = false"),
        "{root}"
    );
    assert_eq!(
        std::fs::read_to_string(member.join("Cargo.toml")).unwrap(),
        member_cargo
    );
}

/// A5: a package that fails a check (here a `[tools.<name>]` with no Tool
/// to carry it) fails the command and is left exactly as it was; in a
/// project, the root keeps its aomi.toml too, and once the package is
/// fixed the same command finishes the job.
#[test]
fn a_failed_package_fails_migrate_and_stays_retryable() {
    let p = |path: &Path| path.to_str().unwrap().to_owned();
    let snapshot = |dir: &Path| {
        let mut files = Vec::new();
        for name in ["aomi.toml", "onchain.toml", "src/lib.rs"] {
            files.push(std::fs::read_to_string(dir.join(name)).ok());
        }
        files.push(dir.join("aomi.yaml").exists().then(String::new));
        files
    };
    let broken = LIB.replace("\"rates\"", "\"rate\"");
    let tmp = tempfile::tempdir().unwrap();

    let dir = tmp.path().join("lend");
    write_package(&dir);
    std::fs::write(dir.join("src/lib.rs"), &broken).unwrap();
    let before = snapshot(&dir);
    let (failed, ok) = core(&["migrate", &p(&dir)]);
    assert!(!ok, "{failed}");
    let message = failed["error"]["message"].as_str().unwrap();
    assert!(message.contains("tool rates: no `const NAME"), "{message}");
    assert!(message.ends_with("nothing was changed"), "{message}");
    assert_eq!(snapshot(&dir), before);
    let copy = tmp.path().join("copy");
    assert!(!core(&["migrate", &p(&dir), "--out", &p(&copy)]).1);
    assert!(!copy.exists());

    // A project: one package converts, one fails.
    let root = tmp.path().join("project");
    write_package(&root.join("packages/good"));
    let bad = root.join("packages/bad");
    write_package(&bad);
    std::fs::write(bad.join("src/lib.rs"), &broken).unwrap();
    let root_toml = "[project]\npublisher = \"alice\"\n\n[[packages]]\npath = \"packages/good\"\n\n[[packages]]\npath = \"packages/bad\"\n";
    std::fs::write(root.join("aomi.toml"), root_toml).unwrap();
    let bad_before = snapshot(&bad);
    let (failed, ok) = core(&["migrate", &p(&root)]);
    assert!(!ok, "{failed}");
    assert!(
        failed["error"]["message"]
            .as_str()
            .unwrap()
            .contains("packages/bad"),
        "{failed}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("aomi.toml")).unwrap(),
        root_toml
    );
    assert!(!root.join("aomi.yaml").exists());
    assert_eq!(snapshot(&bad), bad_before);
    assert!(root.join("packages/good/aomi.yaml").exists());

    // Fixed, the same command finishes.
    std::fs::write(bad.join("src/lib.rs"), LIB).unwrap();
    let (migrated, ok) = core(&["migrate", &p(&root)]);
    assert!(ok, "{migrated}");
    assert_eq!(
        migrated["packages"][0]["result"]["already_converted"], true,
        "{migrated}"
    );
    assert_eq!(
        migrated["packages"][1]["result"]["identical"], true,
        "{migrated}"
    );
    assert!(root.join("aomi.yaml").exists() && !root.join("aomi.toml").exists());
    assert!(bad.join("aomi.yaml").exists() && !bad.join("aomi.toml").exists());
}
