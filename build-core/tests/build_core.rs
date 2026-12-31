//! The binary, run as the TypeScript CLI runs it, against the registry calls
//! the Manager makes at publish.

use std::path::Path;
use std::process::Command;

use aomi_sandbox::Sandbox;
use aomi_spec::{BuiltBy, Bundle, LocalCatalogue, Provenance};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../sandbox/tests/fixtures");

/// Runs the binary; its one JSON line and whether it exited 0.
fn core(args: &[&str]) -> (Value, bool) {
    let out = Command::new(env!("CARGO_BIN_EXE_aomi-build-core"))
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("{e}: {stdout:?} {}", String::from_utf8_lossy(&out.stderr)));
    (value, out.status.success())
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(FIXTURES).join(name)).unwrap()
}

/// The `hello_reader` package folder with `yaml` as its manifest, a file
/// the bundle leaves out, and no component: it is built elsewhere.
fn folder(yaml: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("aomi.yaml"), yaml).unwrap();
    std::fs::write(dir.path().join("icon.svg"), fixture("icon.svg")).unwrap();
    std::fs::write(dir.path().join("README.md"), "not shipped").unwrap();
    dir
}

fn hello() -> String {
    String::from_utf8(fixture("hello_reader.aomi.yaml")).unwrap()
}

/// What the binary records of itself in `provenance.json`; it is built
/// with the same environment as this test.
fn built_by() -> Provenance {
    Provenance {
        bundle_format: aomi_spec::BUNDLE_FORMAT,
        build_core: env!("CARGO_PKG_VERSION").to_owned(),
        build_core_rev: option_env!("AOMI_BUILD_CORE_REV")
            .filter(|rev| !rev.is_empty())
            .map(str::to_owned),
        sdk: None,
        interfaces: Vec::new(),
    }
}

/// The `provenance.json` the binary packs the hello-reader fixture with:
/// it imports `trace` and `types` and carries this SDK's mark.
fn hello_provenance() -> Vec<u8> {
    Provenance {
        interfaces: vec![
            "aomi:package/trace@2.0.0".into(),
            "aomi:package/types@2.0.0".into(),
        ],
        sdk: Some("8.2.0".into()),
        ..built_by()
    }
    .bytes()
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// An upload as a client might make it: members out of order, with real
/// modes, times and a directory entry.
fn upload(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Directory);
    header.set_size(0);
    header.set_mode(0o755);
    builder.append_data(&mut header, "./", &[][..]).unwrap();
    for (name, data) in members.iter().rev() {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o600);
        header.set_mtime(1_763_000_000);
        builder
            .append_data(&mut header, format!("./{name}"), *data)
            .unwrap();
    }
    builder.into_inner().unwrap()
}

/// What the Manager answers an upload with, before it stores anything:
/// `Bundle::from_tar`, then the release check in the sandbox.
async fn manager_publish(tar: &[u8]) -> Value {
    let checked = match Bundle::from_tar(tar, &LocalCatalogue) {
        Ok(bundle) => bundle
            .check(
                &Sandbox::new().unwrap(),
                "local",
                &aomi_spec::TokenRegistry::default(),
            )
            .await
            .map(|c| c.release),
        Err(rejection) => Err(rejection),
    };
    match checked {
        Ok(release) => json!({ "release": release }),
        Err(r) => json!({ "error": { "code": r.code.as_str(), "message": r.message } }),
    }
}

#[tokio::test]
async fn check_matches_server_publish_validation() {
    let wasm = fixture("hello_reader.wasm");
    let icon = fixture("icon.svg");
    let long_name = hello().replace(
        "  display_name: hello-reader\n",
        "  display_name: A name that is far longer than forty characters\n",
    );
    let next_world = hello().replace("engine: ^2.0", "engine: ^3.0");
    let provenance = hello_provenance();
    let cases: [(&str, String, &[u8], bool); 5] = [
        ("valid", hello(), wasm.as_slice(), false),
        ("long display name", long_name, wasm.as_slice(), false),
        ("next world", next_world, wasm.as_slice(), false),
        ("not a component", hello(), b"\0asm", false),
        ("undeclared member", hello(), wasm.as_slice(), true),
    ];
    let dir = tempfile::tempdir().unwrap();
    for (case, toml, component, extra) in cases {
        let mut members = vec![
            ("aomi.yaml", toml.as_bytes()),
            ("package.wasm", component),
            ("icon.svg", icon.as_slice()),
            ("provenance.json", provenance.as_slice()),
        ];
        if extra {
            members.push(("notes.txt", b"extra"));
        }
        let tar = upload(&members);
        let file = dir.path().join("upload.tar");
        std::fs::write(&file, &tar).unwrap();

        let server = manager_publish(&tar).await;
        let (local, ok) = core(&["check", path(&file)]);
        assert_eq!(local, server, "{case}");
        assert_eq!(ok, server.get("release").is_some(), "{case}");
    }

    // A folder checks as the bundle it packs to.
    let package = folder(&hello());
    let component = dir.path().join("built.wasm");
    std::fs::write(&component, &wasm).unwrap();
    let (local, ok) = core(&["check", path(package.path()), "--wasm", path(&component)]);
    assert!(ok, "{local}");
    let tar = upload(&[
        ("aomi.yaml", hello().as_bytes()),
        ("package.wasm", &wasm),
        ("icon.svg", &icon),
        ("provenance.json", &provenance),
    ]);
    assert_eq!(local, manager_publish(&tar).await);
    assert_eq!(local["release"]["tools"][0]["name"], "price", "{local}");
    assert_eq!(local["release"]["version"], "1.0.0", "{local}");
    assert_eq!(local["release"]["engine"], "^2.0", "{local}");
    assert_eq!(
        local["release"]["provenance"]["interfaces"],
        json!(["aomi:package/trace@2.0.0", "aomi:package/types@2.0.0"]),
        "{local}"
    );
    // An upload without provenance (an older packer) is refused alike.
    let tar = upload(&[
        ("aomi.yaml", hello().as_bytes()),
        ("package.wasm", &wasm),
        ("icon.svg", &icon),
    ]);
    let server = manager_publish(&tar).await;
    assert_eq!(server["error"]["code"], "provenance_invalid", "{server}");
    std::fs::write(dir.path().join("upload.tar"), &tar).unwrap();
    assert_eq!(
        core(&["check", path(&dir.path().join("upload.tar"))]).0,
        server
    );
    // ...and keeps that release for `--packages-dir`.
    let prepared = std::fs::read(package.path().join(aomi_spec::Release::PREPARED)).unwrap();
    let prepared: Value = serde_json::from_slice(&prepared).unwrap();
    assert_eq!(prepared, local["release"]);
}

/// `check` writes the prepared release through a fresh file renamed over
/// it: a declared file of that name is refused, and a link there is
/// replaced, never followed.
#[test]
fn check_never_writes_through_a_declared_file_or_a_link() {
    let prepared = aomi_spec::Release::PREPARED;
    let wasm = Path::new(FIXTURES).join("hello_reader.wasm");
    let declared = hello().replace("  engine: ", &format!("  guards: {prepared}\n  engine: "));
    let package = folder(&declared);
    let guards = br#"{"evaluators": []}"#;
    std::fs::write(package.path().join(prepared), guards).unwrap();
    let (refused, ok) = core(&["check", path(package.path()), "--wasm", path(&wasm)]);
    assert!(!ok, "{refused}");
    assert_eq!(refused["error"]["code"], "manifest_invalid", "{refused}");
    assert_eq!(
        std::fs::read(package.path().join(prepared)).unwrap(),
        guards
    );

    // AB-RV13: nor a declared file that is it but for case, nor the
    // component given as `--wasm`.
    let alias = prepared.to_ascii_uppercase();
    let package = folder(&declared.replace(prepared, &alias));
    std::fs::write(package.path().join(&alias), guards).unwrap();
    let (refused, ok) = core(&["check", path(package.path()), "--wasm", path(&wasm)]);
    assert_eq!(
        (ok, &refused["error"]["code"]),
        (false, &json!("manifest_invalid"))
    );
    let package = folder(&hello());
    let input = package.path().join(prepared);
    std::fs::copy(&wasm, &input).unwrap();
    let (refused, ok) = core(&["check", path(package.path()), "--wasm", path(&input)]);
    assert_eq!(
        (ok, &refused["error"]["code"]),
        (false, &json!("manifest_invalid"))
    );
    assert_eq!(
        std::fs::read(&input).unwrap(),
        std::fs::read(&wasm).unwrap()
    );

    let package = folder(&hello());
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("kept");
    std::fs::write(&target, "kept").unwrap();
    std::os::unix::fs::symlink(&target, package.path().join(prepared)).unwrap();
    let (checked, ok) = core(&["check", path(package.path()), "--wasm", path(&wasm)]);
    assert!(ok, "{checked}");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "kept");
    let written = std::fs::symlink_metadata(package.path().join(prepared)).unwrap();
    assert!(written.is_file());
}

#[test]
fn pack_is_byte_identical_to_manager_repack() {
    let package = folder(&hello());
    let built = tempfile::tempdir().unwrap();
    let component = built.path().join("hello_reader.wasm");
    std::fs::write(&component, fixture("hello_reader.wasm")).unwrap();
    let out = built.path().join("bundle.tar");

    let (packed, ok) = core(&[
        "pack",
        path(package.path()),
        "--wasm",
        path(&component),
        "--out",
        path(&out),
    ]);
    assert!(ok, "{packed}");
    let bytes = std::fs::read(&out).unwrap();

    let wasm = fixture("hello_reader.wasm");
    let icon = fixture("icon.svg");
    let repacked = Bundle::from_tar(
        &upload(&[
            ("aomi.yaml", hello().as_bytes()),
            ("package.wasm", &wasm),
            ("icon.svg", &icon),
            ("provenance.json", &hello_provenance()),
        ]),
        &LocalCatalogue,
    )
    .unwrap();
    assert_eq!(bytes, repacked.bytes());
    assert_eq!(packed["digest"], hex(&bytes));
    assert_eq!(packed["package"], "hello-reader");
    assert_eq!(packed["version"], "1.0.0");
    assert_eq!(packed["engine"], "^2.0");
    assert_eq!(packed["size"], bytes.len());
    let provenance: Provenance = serde_json::from_value(packed["provenance"].clone()).unwrap();
    assert_eq!(provenance.bytes(), hello_provenance());

    // An engine the component's imports fall outside is refused at pack.
    let narrow = folder(&hello().replace("engine: ^2.0", "engine: ^2.1"));
    let (refused, ok) = core(&[
        "pack",
        path(narrow.path()),
        "--wasm",
        path(&component),
        "--out",
        path(&out),
    ]);
    assert!(!ok);
    assert_eq!(
        refused["error"],
        json!({
            "code": "engine_mismatch",
            "message": "the component imports aomi:package/trace@2.0.0, which engine ^2.1 does not allow",
        })
    );

    // A missing declared member is refused, as the Manager refuses it.
    std::fs::remove_file(package.path().join("icon.svg")).unwrap();
    let (refused, ok) = core(&[
        "pack",
        path(package.path()),
        "--wasm",
        path(&component),
        "--out",
        path(&out),
    ]);
    assert!(!ok);
    assert_eq!(refused["error"]["code"], "bundle_invalid", "{refused}");
}

#[test]
fn reads_existing_bundle() {
    let package = folder(&hello());
    std::fs::write(
        package.path().join("package.wasm"),
        fixture("hello_reader.wasm"),
    )
    .unwrap();
    let release = Bundle::pack(package.path(), None, &LocalCatalogue, &BuiltBy::spec()).unwrap();
    let file = package.path().join("release.tar");
    std::fs::write(&file, release.bytes()).unwrap();

    let (read, ok) = core(&["check", path(&file)]);
    assert!(ok, "{read}");
    assert_eq!(read["release"]["digest"], hex(release.bytes()));
    assert_eq!(read["release"]["package"], "hello-reader");
    assert_eq!(read["release"]["size"], release.bytes().len());
    assert_eq!(
        read["release"]["manifest"]["network"]["hosts"],
        json!(["coins.llama.fi"])
    );
}

#[test]
fn contracts_add_from_file() {
    // Listed chains take each new one.
    let package =
        folder(&hello().replace("  engine: ^2.0\n", "  engine: ^2.0\n  chains: [ethereum]\n"));
    let dir = package.path();
    let abi = json!([
        { "type": "function", "name": "supply", "stateMutability": "nonpayable",
          "inputs": [{ "name": "asset", "type": "address" }, { "name": "amount", "type": "uint256" }],
          "outputs": [] },
        { "type": "function", "name": "supply", "stateMutability": "nonpayable",
          "inputs": [{ "name": "amount", "type": "uint256" }], "outputs": [] },
        { "type": "event", "name": "Supply", "anonymous": false,
          "inputs": [{ "name": "onBehalfOf", "type": "address", "indexed": true }] },
        { "type": "constructor", "inputs": [] }
    ]);
    let file = dir.join("pool-abi.json");
    std::fs::write(&file, abi.to_string()).unwrap();

    let (added, ok) = core(&[
        "contracts",
        "add",
        "pool",
        "--file",
        path(&file),
        "--address",
        "ethereum=0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2",
        "--package",
        path(dir),
    ]);
    assert!(ok, "{added}");
    assert_eq!(
        added,
        json!({ "label": "pool", "kind": "abi", "path": "abi/pool.json",
                "names": ["supply(address,uint256)", "supply(uint256)"],
                "address": { "ethereum": "0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2" } })
    );
    // Trimmed to its functions and events (A15: a watch names the event).
    let written: Value =
        serde_json::from_slice(&std::fs::read(dir.join("abi/pool.json")).unwrap()).unwrap();
    assert_eq!(written, json!(abi.as_array().unwrap()[..3]));
    let yaml = dir.join("aomi.yaml");
    let mut text = std::fs::read_to_string(&yaml).unwrap();
    text.push_str("portfolio:\n  watch:\n    pool:\n      Supply: { holder: onBehalfOf }\n");
    std::fs::write(&yaml, text).unwrap();
    let out = dir.join("watch.aomi");
    let (packed, ok) = core(&["pack", path(dir), "--out", path(&out)]);
    assert!(ok, "{packed}");

    let idl = json!({
        "address": "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD",
        "metadata": { "name": "marinade", "version": "0.1.0", "spec": "0.1.0" },
        "instructions": [
            { "name": "deposit", "discriminator": [1, 2, 3, 4, 5, 6, 7, 8], "accounts": [], "args": [] }
        ]
    });
    let file = dir.join("marinade.json");
    std::fs::write(&file, idl.to_string()).unwrap();
    let (added, ok) = core(&[
        "contracts",
        "add",
        "staking",
        "--file",
        path(&file),
        "--package",
        path(dir),
    ]);
    assert!(ok, "{added}");
    assert_eq!(added["path"], "idl/staking.json");
    assert_eq!(added["names"], json!(["deposit"]));
    assert_eq!(
        added["address"],
        json!({ "solana": "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD" })
    );

    // From Aomi's lookup answer, which must name one contract.
    let lookup = dir.join("lookup.json");
    let answer = |contracts: Value| json!({ "found": true, "count": 1, "contracts": contracts });
    std::fs::write(
        &lookup,
        answer(json!([{ "address": "0xd01607c3C5eCABa394D8be377a08590149325722", "chain_id": 8453, "abi": abi }])).to_string(),
    )
    .unwrap();
    let (added, ok) = core(&[
        "contracts",
        "add",
        "gateway",
        "--lookup",
        path(&lookup),
        "--package",
        path(dir),
    ]);
    assert!(ok, "{added}");
    assert_eq!(added["path"], "abi/gateway.json");
    assert_eq!(
        added["address"]["base"],
        "0xd01607c3C5eCABa394D8be377a08590149325722"
    );
    let manifest = std::fs::read_to_string(dir.join("aomi.yaml")).unwrap();
    assert!(
        manifest.contains("  chains: [ethereum, solana, base]\n"),
        "{manifest}"
    );
    // An ABI with no function is refused, also as human-readable lines.
    let empty = dir.join("empty.json");
    for abi in [json!([]), json!(["event Supply()"])] {
        std::fs::write(&empty, abi.to_string()).unwrap();
        let (refused, ok) = core(&[
            "contracts",
            "add",
            "empty",
            "--file",
            path(&empty),
            "--address",
            "base=0xd01607c3C5eCABa394D8be377a08590149325722",
            "--package",
            path(dir),
        ]);
        assert!(!ok);
        assert_eq!(refused["error"]["code"], "interface_invalid");
        assert_eq!(refused["error"]["message"], "the ABI has no functions");
    }
    std::fs::write(
        &lookup,
        answer(json!([{ "abi": [] }, { "abi": [] }])).to_string(),
    )
    .unwrap();
    let (refused, ok) = core(&[
        "contracts",
        "add",
        "gateway",
        "--lookup",
        path(&lookup),
        "--package",
        path(dir),
    ]);
    assert!(!ok);
    assert_eq!(refused["error"]["code"], "interface_invalid");

    let (refused, ok) = core(&[
        "contracts",
        "add",
        "Pool",
        "--file",
        path(&file),
        "--package",
        path(dir),
    ]);
    assert!(!ok);
    assert_eq!(refused["error"]["code"], "label_invalid");
}

/// The stub keeps the package valid; its proposed writes and checks are
/// valid once uncommented, and `spender` names the package's spender.
#[test]
fn contracts_add_writes_contracts_stub() {
    let package = folder(&hello());
    let dir = package.path();
    let aave = Path::new(env!("CARGO_MANIFEST_DIR")).join("../spec/tests/fixtures/aave/abi");
    let add = |label: &str, abi: &str, addresses: &[&str]| {
        let file = aave.join(abi);
        let mut args = vec![
            "contracts",
            "add",
            label,
            "--file",
            path(&file),
            "--package",
            path(dir),
        ];
        for address in addresses {
            args.extend(["--address", *address]);
        }
        core(&args)
    };
    let (added, ok) = add(
        "pool",
        "pool.json",
        &[
            "ethereum=0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2",
            "base=0xA238Dd80C259a72e81d7e4664a9801593F98d1c5",
        ],
    );
    assert!(ok, "{added}");
    let manifest = std::fs::read_to_string(dir.join("aomi.yaml")).unwrap();
    // Unlisted chains stay implicit: the address keys (D19).
    assert!(!manifest.contains("chains:"), "{manifest}");
    for line in [
        "contracts:\n  pool:\n    addresses: { base: \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\", ethereum: \"0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2\" }\n    abi: abi/pool.json\n",
        "#   pool:\n#     functions:\n#       borrow: { onBehalfOf: $wallet }\n#       repay: { onBehalfOf: $wallet }\n#       repayWithATokens: {}\n#       setUserUseReserveAsCollateral: {}\n#       supply: { onBehalfOf: $wallet }\n#       withdraw: { to: $wallet }\n",
    ] {
        assert!(manifest.contains(line), "{line}\n{manifest}");
    }
    let bundle = Bundle::pack(dir, None, &LocalCatalogue, &BuiltBy::spec()).unwrap();
    assert!(
        bundle.descriptor().unwrap().contracts["pool"]
            .writes
            .is_empty()
    );

    // A token's calls have no check to propose: its approvals are the
    // spender's to declare, and its transfers pay anyone.
    let (added, ok) = add(
        "usdc",
        "usdc.json",
        &[
            "ethereum=0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48",
            "base=0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
        ],
    );
    assert!(ok, "{added}");
    assert_eq!(added["names"], json!(["approve", "transfer"]));
    let manifest = std::fs::read_to_string(dir.join("aomi.yaml")).unwrap();
    assert!(
        manifest
            .contains("#   usdc:\n#     functions:\n#       approve: {}\n#       transfer: {}\n"),
        "{manifest}"
    );

    // The author confirms every proposal, under one calls: section.
    let mut confirmed = String::new();
    for line in manifest.lines() {
        match line.strip_prefix("#") {
            Some(rest) if rest.starts_with("   ") => {
                if !confirmed.contains("\ncalls:\n") {
                    confirmed += "calls:\n";
                }
                confirmed += &format!("{}\n", &rest[1..]);
            }
            _ => confirmed += &format!("{line}\n"),
        }
    }
    std::fs::write(dir.join("aomi.yaml"), confirmed).unwrap();
    let bundle = Bundle::pack(dir, None, &LocalCatalogue, &BuiltBy::spec()).unwrap();
    let descriptor = bundle.descriptor().unwrap();
    assert_eq!(descriptor.contracts["pool"].writes.len(), 6);
    assert_eq!(
        descriptor.contracts["pool"].writes[0].checks[0].name,
        "onBehalfOf"
    );
    assert!(descriptor.contracts["usdc"].writes[0].checks.is_empty());

    // A contract on another chain keeps them implicit, and the package packs.
    let (added, ok) = add(
        "arbitrum-pool",
        "pool.json",
        &["arbitrum=0x794a61358D6845594F94dc1DB02A252b5b4814aD"],
    );
    assert!(ok, "{added}");
    let manifest = std::fs::read_to_string(dir.join("aomi.yaml")).unwrap();
    assert!(!manifest.contains("chains:"), "{manifest}");
    let bundle = Bundle::pack(dir, None, &LocalCatalogue, &BuiltBy::spec()).unwrap();
    assert_eq!(
        bundle.manifest().chains.as_deref().unwrap(),
        ["arbitrum", "base", "ethereum"]
    );

    let (refused, ok) = add(
        "pool",
        "pool.json",
        &["ethereum=0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2"],
    );
    assert!(!ok);
    assert_eq!(refused["error"]["code"], "label_exists", "{refused}");
    let (refused, ok) = add("vault", "pool.json", &[]);
    assert!(!ok);
    assert_eq!(refused["error"]["code"], "address_missing", "{refused}");
    let (refused, ok) = add(
        "vault",
        "pool.json",
        &["solana=MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD"],
    );
    assert!(!ok);
    assert_eq!(refused["error"]["code"], "chain_invalid", "{refused}");
}

#[test]
fn doctor_reports_the_servers_checks_without_building() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    std::fs::write(
        dir.join("aomi.yaml"),
        "project:\n  publisher: alice\npackages: [packages/hello, packages/broken]\n",
    )
    .unwrap();
    for (name, toml) in [
        ("hello", hello()),
        ("broken", hello().replace("engine: ^2.0", "engine: ^7.0")),
    ] {
        let package = dir.join("packages").join(name);
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("aomi.yaml"), toml).unwrap();
        std::fs::write(package.join("icon.svg"), fixture("icon.svg")).unwrap();
        std::fs::write(package.join("package.wasm"), fixture("hello_reader.wasm")).unwrap();
    }

    let (report, ok) = core(&["doctor", path(dir)]);
    assert!(ok);
    assert_eq!(report["ok"], false, "{report}");
    let subjects: Vec<_> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["level"].as_str().unwrap(), f["subject"].as_str().unwrap()))
        .collect();
    // hello's folder is not named hello-reader; broken names an engine this
    // host does not serve.
    assert_eq!(
        subjects,
        [("warn", "packages/hello"), ("error", "packages/broken")],
        "{report}"
    );
}

/// An instructions-only package, like `aomi/erc20`: it checks and packs with
/// no component. The official packages are checked in their own repo's CI.
#[test]
fn a_text_only_package_packs_without_wasm() {
    let package = tempfile::tempdir().unwrap();
    std::fs::write(
        package.path().join("aomi.yaml"),
        r#"package:
  name: tokens
  display_name: Tokens
  description: Token calls on any EVM chain.
  version: 0.3.0
  engine: ^2.0
  chains: [evm]
  tags: [wallet]
  skills:
    - { id: tokens, path: skills/tokens.md, description: Token calls on any EVM chain. }
"#,
    )
    .unwrap();
    std::fs::create_dir(package.path().join("skills")).unwrap();
    std::fs::write(
        package.path().join("skills/tokens.md"),
        "## Tokens\nRead decimals first.\n",
    )
    .unwrap();
    let (checked, ok) = core(&["check", path(package.path())]);
    assert!(ok, "{checked}");
    assert_eq!(checked["release"]["package"], "tokens");
    assert_eq!(checked["release"]["version"], "0.3.0");
    assert_eq!(checked["release"]["engine"], "^2.0");
    assert_eq!(checked["release"]["contract"], 2);
    assert_eq!(
        serde_json::from_value::<Provenance>(checked["release"]["provenance"].clone()).unwrap(),
        built_by(),
        "text-only: no SDK, no interfaces"
    );
    let out = package.path().join("tokens.tar");
    let (packed, ok) = core(&["pack", path(package.path()), "--out", path(&out)]);
    assert!(ok, "{packed}");
    let bundle = Bundle::from_tar(&std::fs::read(&out).unwrap(), &LocalCatalogue).unwrap();
    assert!(bundle.wasm().is_none());
    assert_eq!(bundle.manifest().skills.len(), 1);

    // `manifest` names the package without the files it names.
    std::fs::remove_dir_all(package.path().join("skills")).unwrap();
    let (named, ok) = core(&["manifest", path(package.path())]);
    assert!(ok, "{named}");
    assert_eq!(named, json!({ "package": "tokens" }));
    assert!(!core(&["check", path(package.path())]).1);

    // Nor the rest of the file: without its description it is still named,
    // and `pack` refuses it.
    let yaml = package.path().join("aomi.yaml");
    let text = std::fs::read_to_string(&yaml).unwrap();
    let line = "  description: Token calls on any EVM chain.\n";
    std::fs::write(&yaml, text.replace(line, "")).unwrap();
    assert_eq!(core(&["manifest", path(package.path())]).0, named);
    let (refused, ok) = core(&["pack", path(package.path()), "--out", path(&out)]);
    assert!(
        !ok && refused["error"]["code"] == "manifest_invalid",
        "{refused}"
    );
}

/// What `evm_get_contract` and `svm_get_program` return, `reference` and
/// all, is what `contracts add --lookup` takes: the stub it writes starts
/// with the reference, and the package packs. The model's view of an ABI,
/// one human-readable line per entry, is taken too.
#[test]
fn lookup_reference_round_trips_through_contracts_add() {
    use aomi_spec::Contract;
    use std::collections::BTreeMap;

    let package = folder(&hello());
    let dir = package.path();
    let pool = "0xA238Dd80C259a72e81d7e4664a9801593F98d1c5";
    let reference = Contract::reference(
        &Contract::label("Aave Pool V3"),
        &BTreeMap::from([("base".to_owned(), pool.to_owned())]),
    );
    let abi = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../spec/tests/fixtures/aave/abi/pool.json"),
    )
    .unwrap();
    let answer = json!({ "found": true, "count": 1, "contracts": [{
        "address": pool, "chain": "base", "chain_id": 8453, "name": "Aave Pool V3",
        "reference": reference, "abi": serde_json::from_str::<Value>(&abi).unwrap(),
    }] });
    let marinade = "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD";
    let program = json!({ "found": true, "count": 1, "programs": [{
        "program_id": marinade, "cluster": "mainnet-beta", "name": "Marinade Finance",
        "reference": Contract::reference(
            &Contract::label("Marinade Finance"),
            &BTreeMap::from([("solana".to_owned(), marinade.to_owned())]),
        ),
        "idl": { "address": marinade, "metadata": { "name": "marinade", "version": "0.1.0", "spec": "0.1.0" },
                 "instructions": [{ "name": "deposit", "discriminator": [1, 2, 3, 4, 5, 6, 7, 8], "accounts": [], "args": [] }] },
    }] });
    let lines = json!({ "contracts": [{
        "address": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913", "chain_id": 8453,
        "abi": ["function approve(address spender, uint256 value) returns (bool)",
                "function balanceOf(address account) view returns (uint256)",
                "event Approval(address indexed owner, address indexed spender, uint256 value)"],
    }] });
    for (answer, label) in [
        (answer, "aave-pool-v3"),
        (program, "marinade-finance"),
        (lines, "usdc"),
    ] {
        let file = dir.join(format!("{label}.json"));
        std::fs::write(&file, answer.to_string()).unwrap();
        let (added, ok) = core(&[
            "contracts",
            "add",
            label,
            "--lookup",
            path(&file),
            "--package",
            path(dir),
        ]);
        assert!(ok, "{added}");
        let manifest = std::fs::read_to_string(dir.join("aomi.yaml")).unwrap();
        if let Some(reference) = answer
            .pointer("/contracts/0/reference")
            .or(answer.pointer("/programs/0/reference"))
        {
            let reference = reference.as_str().unwrap();
            assert!(reference.starts_with(&format!("  {label}:\n")));
            assert!(manifest.contains(reference), "{reference}\n{manifest}");
        }
    }
    let usdc: Value =
        serde_json::from_slice(&std::fs::read(dir.join("abi/usdc.json")).unwrap()).unwrap();
    let names: Vec<_> = usdc
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].clone())
        .collect();
    assert_eq!(
        names,
        [json!("approve"), json!("balanceOf"), json!("Approval")]
    );
    let bundle = Bundle::pack(dir, None, &LocalCatalogue, &BuiltBy::spec()).unwrap();
    let contracts = &bundle.descriptor().unwrap().contracts;
    assert_eq!(
        contracts["aave-pool-v3"].address["base"],
        pool.to_ascii_lowercase()
    );
    assert_eq!(contracts["marinade-finance"].address["solana"], marinade);
    assert_eq!(contracts["usdc"].reads, ["balanceOf(address)"]);
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The registry's Aave fixture: two contracts and a token under `[contracts]`.
const AAVE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../spec/tests/fixtures/aave");

fn findings(dir: &Path) -> Value {
    let (report, ok) = core(&["doctor", path(dir)]);
    assert!(ok, "{report}");
    report
}

#[test]
fn init_writes_schema_line() {
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path().join("lend-kit");
    let (made, ok) = core(&["init", path(&dir), "--publisher", "alice"]);
    assert!(ok, "{made}");
    let yaml = std::fs::read_to_string(dir.join("packages/lend-kit/aomi.yaml")).unwrap();
    assert!(
        yaml.contains("\n  version: 0.1.0\n  engine: ^2.0\n"),
        "{yaml}"
    );
    let schema = yaml
        .lines()
        .next()
        .unwrap()
        .strip_prefix("# yaml-language-server: $schema=")
        .unwrap();
    // The line points at the schema copy, relative to the package's file.
    let copy = std::fs::read_to_string(dir.join("packages/lend-kit").join(schema)).unwrap();
    let copy: Value = serde_json::from_str(&copy).unwrap();
    assert_eq!(copy, aomi_spec::PackageManifest::schema());
    assert_eq!(
        std::fs::read_to_string(dir.join("aomi.yaml")).unwrap(),
        "# yaml-language-server: $schema=aomi.schema.json\nproject:\n  publisher: alice\npackages: [packages/lend-kit]\n"
    );
    assert_eq!(findings(&dir)["ok"], true);

    let (again, ok) = core(&["init", path(&dir), "--publisher", "alice"]);
    assert!(!ok && again["error"]["code"] == "project_exists", "{again}");
    let named = parent.path().join("Bad Name");
    let (bad, ok) = core(&["init", path(&named), "--publisher", "alice"]);
    assert!(!ok && bad["error"]["code"] == "name_invalid", "{bad}");
}

/// `init` never overwrites an author's files: a schema that differs stays
/// and refuses, an identical one is reused; `tool add` never stubs over an
/// unreadable `src/lib.rs`.
#[test]
fn scaffold_never_overwrites_an_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let schema = dir.path().join("aomi.schema.json");
    std::fs::write(&schema, "mine").unwrap();
    let (refused, ok) = core(&[
        "init",
        path(dir.path()),
        "--publisher",
        "alice",
        "--name",
        "p",
    ]);
    assert!(!ok && refused["error"]["code"] == "io", "{refused}");
    assert_eq!(std::fs::read_to_string(&schema).unwrap(), "mine");
    let same = serde_json::to_string_pretty(&aomi_spec::PackageManifest::schema()).unwrap() + "\n";
    std::fs::write(&schema, &same).unwrap();
    let (made, ok) = core(&[
        "init",
        path(dir.path()),
        "--publisher",
        "alice",
        "--name",
        "p",
    ]);
    assert!(ok, "{made}");

    let package = dir.path().join("packages/p");
    let lib = package.join("src/lib.rs");
    std::fs::create_dir_all(package.join("src")).unwrap();
    std::fs::write(&lib, b"\xff\xfe not utf-8").unwrap();
    let (refused, ok) = core(&["tool", "add", "price", "--package", path(&package)]);
    assert!(!ok && refused["error"]["code"] == "io", "{refused}");
    assert_eq!(std::fs::read(&lib).unwrap(), b"\xff\xfe not utf-8");
}

#[test]
fn doctor_warns_on_scaffold_copy_and_accepts_base_sepolia() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(
        core(&[
            "init",
            path(root),
            "--publisher",
            "alice",
            "--name",
            "rates"
        ])
        .1
    );
    let package = root.join("packages/rates");
    let report = findings(root);
    assert_eq!(report["ok"], true, "{report}");
    let warnings = report["findings"].as_array().unwrap();
    assert_eq!(warnings.len(), 4, "{report}");
    for field in [
        "package.description",
        "skill rates",
        "skills/rates.md",
        "no icon",
    ] {
        assert!(
            warnings.iter().any(|f| f["level"] == "warn"
                && f["subject"] == "packages/rates"
                && f["message"].as_str().unwrap().contains(field)),
            "{report}"
        );
    }
    let file = package.join("aomi.yaml");
    let text = std::fs::read_to_string(&file)
        .unwrap()
        .replace("TODO: ", "")
        .replace(
            "  engine:",
            "  icon: icon.svg\n  chains: [base-sepolia]\n  engine:",
        );
    std::fs::write(file, text).unwrap();
    std::fs::write(package.join("icon.svg"), fixture("icon.svg")).unwrap();
    std::fs::write(
        package.join("skills/rates.md"),
        "# Rates\n\nRead current rates.",
    )
    .unwrap();
    assert_eq!(findings(&package), json!({"ok": true, "findings": []}));
    assert_eq!(aomi_sdk::chain::evm_chain_name(84532), Some("base-sepolia"));
    assert!(aomi_spec::CHAINS.contains(&("base-sepolia", aomi_sandbox::Family::Evm, Some(84532))));
}

/// A package that works but looks unfinished to a person: each finding names
/// the labels and what to write, and a finished one has none.
#[test]
fn doctor_teaches_icons_names_and_tokens() {
    const FINISHED: &str = r#"package:
  name: vaults
  display_name: Vaults
  description: Deposit in vaults.
  version: 1.0.0
  engine: ^2.0
  icon: icon.svg
contracts:
  router:
    name: "Vault router"
    addresses: { base: "0x0000000000000000000000000000000000000001" }
  factory:
    name: "Vault factory"
    addresses: { base: "0x0000000000000000000000000000000000000002" }
  usdc:
    addresses: { base: "0x0000000000000000000000000000000000000003" }
  dai:
    abi: abi/token.json
    addresses: { base: "0x0000000000000000000000000000000000000004" }
  share:
    abi: abi/share.json
    addresses: { base: "0x0000000000000000000000000000000000000005" }
  found:
    name: "Any vault"
    abi: abi/share.json
    claim: { parent: factory }
tokens:
  usdc: aomi/tokens
  dai: aomi/tokens
  share: { symbol: vUSDC, name: Vault USDC, decimals: 18, underlying: usdc }
calls:
  router:
    spender: [usdc]
    functions: { deposit: {} }
"#;
    let root = tempfile::tempdir().unwrap();
    let package = root.path().join("vaults");
    std::fs::create_dir_all(package.join("abi")).unwrap();
    std::fs::write(package.join("icon.svg"), fixture("icon.svg")).unwrap();
    let view = |name: &str, inputs: Value| json!({"type": "function", "name": name, "stateMutability": "view", "inputs": inputs, "outputs": []});
    let token = [
        view("symbol", json!([])),
        view("decimals", json!([])),
        view("balanceOf", json!([{"name": "owner", "type": "address"}])),
    ];
    let redeem = json!({"type": "function", "name": "redeem", "stateMutability": "nonpayable", "inputs": [{"name": "shares", "type": "uint256"}], "outputs": []});
    let approve = json!({"type": "function", "name": "approve", "stateMutability": "nonpayable", "inputs": [{"name": "spender", "type": "address"}, {"name": "value", "type": "uint256"}], "outputs": []});
    let share = [&token[..], &[view("asset", json!([])), redeem]].concat();
    let router = json!([{"type": "function", "name": "deposit", "stateMutability": "nonpayable", "inputs": [], "outputs": []}]);
    for (name, abi) in [
        ("token", json!([&token[..], &[approve]].concat())),
        ("share", json!(share)),
        ("router", router),
    ] {
        std::fs::write(package.join(format!("abi/{name}.json")), abi.to_string()).unwrap();
    }
    let messages = |yaml: &str| -> Vec<String> {
        std::fs::write(package.join("aomi.yaml"), yaml).unwrap();
        let report = findings(&package);
        assert_eq!(report["ok"], true, "{report}");
        (report["findings"].as_array().unwrap().iter())
            .map(|f| f["message"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(messages(FINISHED), Vec::<String>::new());

    let unfinished = FINISHED
        .replace("  icon: icon.svg\n", "")
        .replace("    name: \"Vault router\"\n", "")
        .replace("    name: \"Vault factory\"\n", "")
        .replace("  usdc: aomi/tokens\n  dai: aomi/tokens\n", "")
        .replace(", underlying: usdc", "");
    let found = messages(&unfinished);
    assert_eq!(found.len(), 4, "{found:?}");
    for (message, start) in found.iter().zip([
        "no icon",
        "contracts without a name: factory, router;",
        "tokens without a tokens entry: dai, usdc;",
        "tokens that wrap another without underlying: share;",
    ]) {
        assert!(message.starts_with(start), "{message}");
    }

    for rules in [
        "{ functions: { \"redeem(uint256)\": {} } }",
        "{ spender: true, functions: {} }",
    ] {
        let found = messages(&format!("{FINISHED}  found: {rules}\n"));
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].starts_with("calls rules that check nothing: found;"),
            "{found:?}"
        );
    }

    // Publishing refuses a rule on a listed token. One that only warns may stay.
    for (rules, expected) in [
        ("{ functions: { approve: { value: $nonzero } } }", 1),
        (
            "{ functions: { approve: {} }, warn: { approve: { value: $nonzero } } }",
            0,
        ),
    ] {
        let found = messages(&format!("{FINISHED}  dai: {rules}\n"));
        assert_eq!(found.len(), expected, "{found:?}");
        assert!(found.iter().all(|message| {
            message.starts_with("calls rules on a token Aomi lists: dai approve;")
        }));
    }

    // One contract is the package itself: it needs no name.
    let single = "contracts:\n  router:\n    addresses: { base: \"0x0000000000000000000000000000000000000001\" }\n";
    let head = FINISHED.split("contracts:").next().unwrap();
    assert_eq!(messages(&format!("{head}{single}")), Vec::<String>::new());
}

/// The `rustc` cargo runs decides, not what rustup lists: Homebrew's has no
/// wasm target however many rustup installed.
#[cfg(unix)]
#[test]
fn doctor_checks_the_rustc_cargo_uses() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let package = root.path().join("hello-reader");
    std::fs::create_dir(&package).unwrap();
    std::fs::write(package.join("aomi.yaml"), hello()).unwrap();
    std::fs::write(package.join("icon.svg"), fixture("icon.svg")).unwrap();
    std::fs::write(package.join("Cargo.toml"), "").unwrap();
    let rustc = root.path().join("rustc");
    let message = |sysroot: &Path| {
        std::fs::write(&rustc, format!("#!/bin/sh\necho '{}'\n", sysroot.display())).unwrap();
        std::fs::set_permissions(&rustc, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_aomi-build-core"))
            .args(["doctor", path(&package)])
            .env("RUSTC", &rustc)
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        report["findings"][0]["message"].as_str().map(str::to_owned)
    };
    let homebrew = root.path().join("Cellar/rust/1.98.0");
    let said = message(&homebrew).unwrap();
    assert!(
        said.contains(path(&homebrew)) && said.contains("https://rustup.rs"),
        "{said}"
    );
    let toolchain = root.path().join("toolchains/stable");
    let said = message(&toolchain).unwrap();
    assert!(
        said.ends_with("; run rustup target add wasm32-wasip2"),
        "{said}"
    );
    std::fs::create_dir_all(toolchain.join("lib/rustlib/wasm32-wasip2")).unwrap();
    assert_eq!(message(&toolchain), None);
}

#[test]
fn new_package_and_agent_join_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (refused, ok) = core(&["new", "package", "quotes", "--root", path(dir)]);
    assert!(
        !ok && refused["error"]["code"] == "not_a_project",
        "{refused}"
    );
    assert!(
        core(&[
            "init",
            path(dir),
            "--publisher",
            "alice",
            "--name",
            "prices"
        ])
        .1
    );

    let (made, ok) = core(&["new", "package", "quotes", "--root", path(dir)]);
    assert!(ok, "{made}");
    assert_eq!(
        made,
        json!({ "package": "quotes", "path": "packages/quotes" })
    );
    let (again, ok) = core(&["new", "package", "quotes", "--root", path(dir)]);
    assert!(!ok && again["error"]["code"] == "package_exists", "{again}");

    let (agent, ok) = core(&["new", "agent", "desk", "--root", path(dir)]);
    assert!(ok, "{agent}");
    let (listed, ok) = core(&["manifest", path(dir)]);
    assert!(ok, "{listed}");
    assert_eq!(
        listed,
        json!({
            "publisher": "alice",
            "packages": [
                { "path": "packages/prices", "package": "prices", "contracts": false },
                { "path": "packages/quotes", "package": "quotes", "contracts": false },
            ],
            "agents": [{ "name": "desk", "voice": "agents/desk.md" }],
        })
    );
    let root = std::fs::read_to_string(dir.join("aomi.yaml")).unwrap();
    assert!(
        root.contains("packages: [alice/prices, alice/quotes]"),
        "{root}"
    );
    assert!(root.contains("model_cost: person"), "{root}");
    assert!(root.contains("audience: signed-in"), "{root}");
    assert_eq!(findings(dir)["ok"], true, "{}", findings(dir));
    let (again, ok) = core(&["new", "agent", "desk", "--root", path(dir)]);
    assert!(!ok && again["error"]["code"] == "agent_exists", "{again}");

    // Listing a package reads the declaration, without requiring the ABI
    // or validating the rest of the manifest before pack.
    for (fields, generates) in [
        ("contracts: { vault: { abi: abi/vault.json } }", true),
        ("tokens: { coin: { symbol: COIN } }", true),
        ("tokens: { coin: 'alice/tokens:coin' }", false),
        ("contracts: {}", false),
    ] {
        std::fs::write(
            dir.join("packages/quotes/aomi.yaml"),
            format!("package: {{ name: quotes }}\n{fields}\n"),
        )
        .unwrap();
        let (listed, ok) = core(&["manifest", path(dir)]);
        assert!(ok, "{listed}");
        assert_eq!(listed["packages"][1]["contracts"], generates, "{fields}");
    }

    // A package that does not read is named in the listing, not fatal.
    std::fs::write(dir.join("packages/quotes/aomi.yaml"), "package: {}\n").unwrap();
    let (listed, ok) = core(&["manifest", path(dir)]);
    assert!(ok, "{listed}");
    assert!(
        listed["packages"][1]["error"]
            .as_str()
            .unwrap()
            .starts_with("manifest_invalid: "),
        "{listed}"
    );
}

#[test]
fn tool_add_writes_a_listed_stub() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    assert!(
        core(&[
            "init",
            path(dir),
            "--publisher",
            "alice",
            "--name",
            "prices"
        ])
        .1
    );
    let package = dir.join("packages/prices");
    let (added, ok) = core(&["tool", "add", "price", "--package", path(&package)]);
    assert!(ok, "{added}");
    let cargo = std::fs::read_to_string(package.join("Cargo.toml")).unwrap();
    let parsed: toml::Table = cargo.parse().unwrap();
    assert_eq!(parsed["package"]["name"].as_str(), Some("prices"));
    let sdk = &parsed["dependencies"]["aomi-sdk"];
    assert_eq!(
        sdk["git"].as_str(),
        Some("https://github.com/aomi-labs/aomi-sdk")
    );
    let rev = env!("AOMI_SDK_GIT_REV");
    assert_eq!(rev.len(), 40, "build.rs found no commit");
    assert_eq!(sdk["rev"].as_str(), Some(rev));
    assert!(core(&["tool", "add", "quote_fee", "--package", path(&package)]).1);
    let lib = std::fs::read_to_string(package.join("src/lib.rs")).unwrap();
    assert!(
        lib.ends_with("aomi_sdk::package!(Price, QuoteFee);\n"),
        "{lib}"
    );
    assert!(lib.contains("impl aomi_sdk::Tool for QuoteFee {"));
    assert!(lib.contains("const NAME: &'static str = \"quote_fee\";"));
    assert_eq!(findings(dir)["ok"], true);

    for (name, code) in [("price", "tool_exists"), ("Price", "name_invalid")] {
        let (refused, ok) = core(&["tool", "add", name, "--package", path(&package)]);
        assert!(!ok && refused["error"]["code"] == code, "{refused}");
    }
}

#[test]
fn gen_types_match_descriptor() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("aave");
    std::fs::create_dir_all(package.join("abi")).unwrap();
    for file in [
        "aomi.yaml",
        "abi/pool.json",
        "abi/gateway.json",
        "abi/usdc.json",
    ] {
        std::fs::copy(Path::new(AAVE).join(file), package.join(file)).unwrap();
    }
    let (made, ok) = core(&["gen", path(&package)]);
    assert!(ok, "{made}");
    // What `calls` leaves out gets no types, and `gen` says so.
    assert_eq!(
        made["untyped"],
        json!([
            "gateway: no call types for borrowETH(address,uint256,uint256,uint16), repayETH(address,uint256,uint256,address); list a function under calls.gateway.functions to get one",
            "pool: no call types for repayWithATokens(address,uint256,uint256), setUserUseReserveAsCollateral(address,bool); list a function under calls.pool.functions to get one",
            "usdc: no call types for transfer(address,uint256); list a function under calls.usdc.functions to get one"
        ])
    );

    let out = dir.path().join("aave.tar");
    let descriptor_path = package.join("generated/descriptor.json");
    let expected = std::fs::read(&descriptor_path).unwrap();
    std::fs::write(&descriptor_path, b"stale").unwrap();
    let (built, ok) = core(&["build", "--dir", path(&package), "--out", path(&out)]);
    assert!(ok, "{built}");
    assert_eq!(std::fs::read(&descriptor_path).unwrap(), expected);
    let bundle = Bundle::from_tar(&std::fs::read(&out).unwrap(), &LocalCatalogue).unwrap();
    let packed = bundle.member("descriptor.json").unwrap();
    let generated = std::fs::read(package.join("generated/descriptor.json")).unwrap();
    assert_eq!(generated, packed);
    let types = std::fs::read_to_string(package.join("generated/contracts.ts")).unwrap();
    let body = types
        .split_once("export const contracts = ")
        .and_then(|(_, rest)| rest.split_once(" as const;"))
        .unwrap()
        .0;
    let descriptor: Value = serde_json::from_slice(packed).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(body).unwrap(),
        descriptor["contracts"]
    );
    let pool = &descriptor["contracts"]["pool"];
    assert!(
        pool["writes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["name"] == "supply")
    );

    // The doctor names a stale copy once the contracts change.
    let stale = |dir: &Path| {
        let report = findings(dir);
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["message"].as_str().unwrap().contains("stale"))
    };
    assert!(!stale(&package));
    let yaml = std::fs::read_to_string(package.join("aomi.yaml")).unwrap();
    std::fs::write(
        package.join("aomi.yaml"),
        yaml.replace(
            "    spender: true\n    payable",
            "    spender: false\n    payable",
        ),
    )
    .unwrap();
    assert!(stale(&package));

    let text = tempfile::tempdir().unwrap();
    assert!(
        core(&[
            "init",
            path(text.path()),
            "--publisher",
            "alice",
            "--name",
            "notes"
        ])
        .1
    );
    let (refused, ok) = core(&["gen", path(&text.path().join("packages/notes"))]);
    assert!(
        !ok && refused["error"]["code"] == "contracts_missing",
        "{refused}"
    );
}

/// A call's host: it has no secrets and serves no chain.
struct NoHost;

#[async_trait::async_trait]
impl aomi_sandbox::HostServices for NoHost {
    async fn secret(
        &self,
        _: &str,
        _: &str,
        _: aomi_sandbox::SecretOwner,
        _: Option<&str>,
    ) -> Option<String> {
        None
    }

    async fn evm_read(
        &self,
        _: u64,
        _: &aomi_sandbox::View,
        _: &str,
        _: &Value,
    ) -> Result<aomi_sandbox::ReadReply, aomi_sandbox::Error> {
        Err(unserved())
    }

    async fn svm_read(
        &self,
        _: &str,
        _: &str,
        _: &Value,
    ) -> Result<aomi_sandbox::ReadReply, aomi_sandbox::Error> {
        Err(unserved())
    }

    async fn simulate(
        &self,
        _: &aomi_sandbox::SimRequest,
    ) -> Result<aomi_sandbox::SimResult, aomi_sandbox::Error> {
        Err(unserved())
    }
}

fn unserved() -> aomi_sandbox::Error {
    aomi_sandbox::Error::new(aomi_sandbox::ErrorCode::ChainReadFailed, "unused")
}

/// A package an author builds with aomi-sdk 8 (`tests/fixtures/sdk8`) packs
/// and checks with this binary, then loads and runs in this checkout's
/// sandbox as the runtime loads a live release.
#[tokio::test]
async fn public_build_loads_on_this_host() {
    let sdk8 = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sdk8");
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("hello-reader");
    std::fs::create_dir(&package).unwrap();
    for file in ["aomi.yaml", "icon.svg"] {
        std::fs::copy(sdk8.join(file), package.join(file)).unwrap();
    }
    let wasm = sdk8.join("hello_reader.wasm");
    let out = dir.path().join("hello-reader.tar");
    let (packed, ok) = core(&[
        "pack",
        path(&package),
        "--wasm",
        path(&wasm),
        "--out",
        path(&out),
    ]);
    assert!(ok, "{packed}");
    let (checked, ok) = core(&["check", path(&out)]);
    assert!(ok, "{checked}");
    assert_eq!(checked["release"]["tools"][0]["name"], "price", "{checked}");
    // Built with this SDK: its mark is in the provenance.
    assert_eq!(checked["release"]["version"], "1.0.0", "{checked}");
    assert_eq!(
        checked["release"]["provenance"]["sdk"], "8.2.0",
        "{checked}"
    );

    let bundle = Bundle::from_tar(&std::fs::read(&out).unwrap(), &LocalCatalogue).unwrap();
    let sandbox = Sandbox::new().unwrap();
    let config = bundle.manifest().config.clone();
    let name = config.package.name.clone();
    let module = aomi_sandbox::PackageModule::new(&sandbox, bundle.wasm().unwrap(), config, name)
        .await
        .unwrap();
    assert_eq!(module.manifest().contract, aomi_spec::WORLD);
    let ctx = aomi_sandbox::CallContext {
        call_id: "call-1".into(),
        thread_id: "thread-1".into(),
        account_id: None,
        agent_id: "aomi/main".into(),
        wallets: Vec::new(),
        chains: vec![aomi_sandbox::Chain::Evm(1)],
        public: false,
        continuation: None,
    };
    let output = sandbox
        .call(&module, "price", "{}", ctx, std::sync::Arc::new(NoHost))
        .await
        .unwrap();
    // The guest ran its own argument check, the SDK's `invalid_args`.
    let refused = output.result.unwrap_err();
    assert_eq!(refused.code, "invalid_args", "{}", refused.message);
    assert!(output.records.is_empty());
}

#[test]
fn doctor_suggests_only_written_chain_and_wallet_migrations() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("reader");
    std::fs::create_dir(&package).unwrap();
    let manifest = "package:\n  name: reader\n  display_name: Reader\n  description: Reads chains\n  version: 1.0.0\n  engine: ^2\n  icon: icon.svg\n  chains: [svm]\npermissions:\n  transactions: [svm]\n";
    std::fs::write(package.join("aomi.yaml"), manifest).unwrap();
    std::fs::write(package.join("icon.svg"), fixture("icon.svg")).unwrap();
    let root = "project:\n  publisher: alice\npackages: [reader]\nagents:\n  - name: demo\n    display_name: Demo\n    model_cost: builder\n    audience: public\n    wallet_rules: { families: [svm] }\n    chains: [evm, solana]\n";
    std::fs::write(dir.path().join("aomi.yaml"), root).unwrap();
    let (report, _) = core(&["doctor", path(dir.path())]);
    assert_eq!(report["ok"], true, "{report}");
    let findings = report["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 3, "{report}");
    for (subject, word) in [
        ("demo", "evm:*"),
        ("demo", "wallet_rules.families"),
        ("reader", "svm:*"),
    ] {
        assert!(
            findings.iter().any(|f| f["subject"] == subject
                && f["level"] == "warn"
                && f["message"].as_str().unwrap().contains(word)),
            "{report}"
        );
    }
    std::fs::write(
        package.join("aomi.yaml"),
        manifest.replace("chains: [svm]", "chains: [\"svm:*\"]"),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("aomi.yaml"),
        root.replace("    wallet_rules: { families: [svm] }\n", "")
            .split("    chains: [evm")
            .next()
            .unwrap(),
    )
    .unwrap();
    let (report, _) = core(&["doctor", path(dir.path())]);
    assert_eq!(report, json!({"ok": true, "findings": []}));
}

#[test]
fn contracts_checks_take_lists_nonzero_warnings_and_tuple_fields() {
    use alloy_dyn_abi::{DynSolType, JsonAbiExt, Specifier};
    use aomi_spec::guards::package::TableAction;

    const ROUTER: &str = "0x111111125421cA6dc452d289314280a0f8842A65";
    const WALLET: &str = "0x2222222222222222222222222222222222222222";
    const FACTORY: &str = "0x420DD381b31aEf6683db6B902084cB0FFECe40Da";
    const OTHER_FACTORY: &str = "0x5e7BB104d84c7CB9B682AaC2F3d509f5F406809A";
    let abi = json!([{
        "type": "function", "name": "swap", "stateMutability": "payable", "outputs": [],
        "inputs": [
            { "name": "desc", "type": "tuple", "components": [
                { "name": "dstReceiver", "type": "address" },
                { "name": "minReturnAmount", "type": "uint256" }
            ] },
            { "name": "mode", "type": "uint8" },
            { "name": "routes", "type": "tuple[]", "internalType": "struct Router.Route[]", "components": [
                { "name": "factory", "type": "address" }
            ] }
        ]
    }]);
    let toml = format!(
        r#"{}contracts:
  router:
    addresses: {{ base: "{ROUTER}" }}
calls:
  router:
    functions:
      swap: {{ desc.dstReceiver: $wallet, mode: [1, 2], routes.factory: ["{FACTORY}", "{OTHER_FACTORY}"] }}
    warn:
      swap: {{ desc.minReturnAmount: $nonzero }}
"#,
        hello()
    );
    let package = folder(&toml);
    std::fs::create_dir(package.path().join("abi")).unwrap();
    std::fs::write(package.path().join("abi/router.json"), abi.to_string()).unwrap();
    let bundle = Bundle::pack(package.path(), None, &LocalCatalogue, &BuiltBy::spec()).unwrap();
    let guards = bundle.guards("p8demo").unwrap().unwrap();
    let row = &guards.writes[0];
    let function = row.function.as_ref().unwrap();
    let checks = row.checks.as_ref().unwrap();
    let minimum = &checks[3];
    assert_eq!(minimum.name(function), "desc.minReturnAmount");
    assert_eq!(minimum.action, TableAction::Warn);

    let args = DynSolType::Tuple(
        function
            .inputs
            .iter()
            .map(|p| p.resolve().unwrap())
            .collect(),
    );
    let wallet = WALLET.parse().unwrap();
    let broken = |input: &str| {
        let encoded = args.coerce_str(input).unwrap().abi_encode_params();
        let values = function.abi_decode_input(&encoded).unwrap();
        checks
            .iter()
            .filter(|check| !check.holds(&values, Some(wallet), 0))
            .map(|check| check.name(function))
            .collect::<Vec<_>>()
    };
    assert!(broken(&format!("(({WALLET},1),2,[({FACTORY}),({OTHER_FACTORY})])")).is_empty());
    assert_eq!(
        broken(&format!("(({FACTORY},0),3,[({FACTORY}),({WALLET})])")),
        [
            "desc.dstReceiver",
            "mode",
            "routes.factory",
            "desc.minReturnAmount"
        ]
    );

    for (invalid, message) in [
        (
            toml.replace("mode: [1, 2]", r#"mode: ["nope"]"#),
            r#""nope" is not a uint8"#,
        ),
        (
            toml.replace("mode: [1, 2]", "mode: []"),
            "an empty list allows nothing",
        ),
        (
            toml.replace("mode: [1, 2]", "mode: 3..=2"),
            r#""3..=2" is not a uint8: the range is empty"#,
        ),
        (
            toml.replace("desc.minReturnAmount", "desc"),
            "$nonzero needs a scalar",
        ),
        (
            toml.replace("desc.minReturnAmount", "routes"),
            "$nonzero needs a scalar",
        ),
        (
            format!("{toml}    titles:\n      swap: \"Swap {{desc.dstReceiver}}\"\n"),
            "must name a top-level argument",
        ),
        (
            toml.replace(
                "contracts:\n",
                &format!("contracts:\n  nonzero:\n    addresses: {{ base: \"{ROUTER}\" }}\n"),
            ),
            "not wallet, nonzero, package",
        ),
    ] {
        std::fs::write(package.path().join("aomi.yaml"), invalid).unwrap();
        let Err(error) = Bundle::pack(package.path(), None, &LocalCatalogue, &BuiltBy::spec())
        else {
            panic!("expected {message}");
        };
        assert!(format!("{error:#}").contains(message), "{error:#}");
    }
}

#[test]
fn limits_deadlines_and_other_arguments_compile_to_rows() {
    const ROUTER: &str = "0x1111111111111111111111111111111111111111";
    const VAULT: &str = "0x3333333333333333333333333333333333333333";
    let abi = json!([{
        "type": "function", "name": "swap", "stateMutability": "nonpayable", "outputs": [],
        "inputs": [
            { "name": "desc", "type": "tuple", "components": [{ "name": "token", "type": "address" }] },
            { "name": "token", "type": "address" },
            { "name": "to", "type": "address" },
            { "name": "amount", "type": "uint256" },
            { "name": "deadline", "type": "uint256" }
        ]
    }]);
    let yaml = format!(
        r#"{}contracts:
  router:
    addresses: {{ base: "{ROUTER}" }}
  vault:
    addresses: {{ base: "{VAULT}" }}
calls:
  router:
    guard: route
    functions:
      swap: {{ token: {{ same_as: desc.token }}, to: [$package, $wallet], amount: {{ max: 1000 }}, deadline: {{ within: 30m }} }}
"#,
        hello()
    );
    let package = folder(&yaml);
    std::fs::create_dir(package.path().join("abi")).unwrap();
    std::fs::write(package.path().join("abi/router.json"), abi.to_string()).unwrap();
    let pack = || {
        Bundle::pack(package.path(), None, &LocalCatalogue, &BuiltBy::spec())
            .and_then(|bundle| bundle.guards("p8demo"))
    };
    let guards = pack().unwrap().unwrap();
    let row = &guards.writes[0];
    assert_eq!(row.verify.as_deref(), Some("route"));
    let expects: Vec<_> = (row.checks.iter().flatten())
        .map(|check| (check.arg, check.expect.join(" | ")))
        .collect();
    let (router, vault) = (ROUTER, VAULT);
    let mut wanted = vec![
        (1, "$same 0.0".to_owned()),
        (2, format!("{router} | {vault} | $wallet")),
        (3, "$max 1000".to_owned()),
        (4, "$within 1800".to_owned()),
    ];
    wanted.sort();
    let mut expects = expects;
    expects.sort();
    assert_eq!(expects, wanted);

    for (from, to, message) in [
        ("max: 1000", "max: lots", "is not a whole number"),
        ("within: 30m", "within: soon", "is not a time such as 30m"),
        (
            "same_as: desc.token",
            "same_as: nope",
            "is not one of its arguments",
        ),
        (
            "same_as: desc.token",
            "same_as: amount",
            "is not of the same EVM type",
        ),
        (
            "to: [$package, $wallet]",
            "to: { max: 1 }",
            "max needs an EVM uint",
        ),
        ("guard: route", "guard: builtin/evm/x", "a guard's name is"),
    ] {
        std::fs::write(package.path().join("aomi.yaml"), yaml.replace(from, to)).unwrap();
        let error = pack().expect_err(message);
        assert!(format!("{error:#}").contains(message), "{error:#}");
    }
}

/// One format everywhere: a project root `aomi.toml` is refused naming the
/// converter, and `migrate` converts it with every package in one pass,
/// proving the project parses back the same.
#[test]
fn a_1x_project_root_is_refused_and_migrates_with_its_packages() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("aomi.toml"),
        "[project]\npublisher = \"alice\"\n\n[[packages]]\npath = \"packages/hello\"\n\n[[agents]]\nname = \"desk\"\ndisplay_name = \"Desk\"\nvoice = \"agents/desk.md\"\npackages = [\"alice/hello-reader@^1\"]\nmodel_cost = \"builder\"\naudience = \"public\"\n\n[agents.wallet_rules]\ndefault = \"ask\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("agents")).unwrap();
    std::fs::write(root.join("agents/desk.md"), "You are Desk.\n").unwrap();
    let package = root.join("packages/hello");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("aomi.toml"),
        "[package]\nname = \"hello-reader\"\ndisplay_name = \"Hello\"\ndescription = \"Prices.\"\nversion = \"1.0.0\"\nengine = \"^1.0\"\nicon = \"icon.svg\"\n\n[network]\nhosts = [\"coins.llama.fi\"]\n",
    )
    .unwrap();
    std::fs::write(package.join("icon.svg"), fixture("icon.svg")).unwrap();

    for args in [
        vec!["manifest", path(root)],
        vec!["new", "package", "more", "--root", path(root)],
        vec!["manifest", path(&package)],
    ] {
        let (refused, ok) = core(&args);
        assert!(!ok, "{args:?} {refused}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("aomi-build-core migrate"),
            "{refused}"
        );
    }
    let (report, _) = core(&["doctor", path(root)]);
    assert_eq!(report["ok"], false, "{report}");

    let out = tempfile::tempdir().unwrap();
    let copy = out.path().join("project");
    let (migrated, ok) = core(&["migrate", path(root), "--out", path(&copy)]);
    assert!(ok, "{migrated}");
    assert_eq!(migrated["project_identical"], true, "{migrated}");
    assert_eq!(
        migrated["project"]["agents"][0]["resolved"], true,
        "{migrated}"
    );
    assert_eq!(
        migrated["packages"][0]["result"]["identical"], true,
        "{migrated}"
    );
    assert!(root.join("aomi.toml").exists(), "the source is only read");
    assert!(!copy.join("aomi.toml").exists() && !copy.join("packages/hello/aomi.toml").exists());
    let yaml = std::fs::read_to_string(copy.join("aomi.yaml")).unwrap();
    assert!(
        yaml.starts_with("project:\n  publisher: alice\npackages: [packages/hello]\nagents:\n"),
        "{yaml}"
    );
    assert!(
        yaml.contains("    wallet_rules: { default: ask }\n"),
        "{yaml}"
    );
    let (listed, ok) = core(&["manifest", path(&copy)]);
    assert!(ok, "{listed}");
    assert_eq!(listed["packages"][0]["package"], "hello-reader", "{listed}");
    assert_eq!(findings(&copy)["ok"], true, "{}", findings(&copy));

    // A file that says both project: and package: is refused.
    let both = format!("{yaml}package:\n  name: x\n");
    std::fs::write(copy.join("aomi.yaml"), both).unwrap();
    let (refused, ok) = core(&["manifest", path(&copy)]);
    assert!(
        !ok && refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not both"),
        "{refused}"
    );
}

#[test]
fn check_enforces_a_supplied_token_registry() {
    let registry = folder(
        r#"package:
  name: tokens
  display_name: Test Tokens
  description: Test token registry
  version: 1.0.0
  engine: ^2.0
  icon: icon.svg
contracts:
  usdc:
    addresses: { base: "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913" }
tokens:
  usdc: { symbol: USDC, name: USD Coin, decimals: 6, icon: icon.svg }
"#,
    );
    let tar = registry.path().join("registry.tar");
    let (result, ok) = core(&["pack", path(registry.path()), "--out", path(&tar)]);
    assert!(ok, "{result}");
    for (address, expected) in [
        ("0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", true),
        ("0x1111111111111111111111111111111111111111", false),
    ] {
        let guest = folder(&format!(
            r#"package:
  name: consumer
  display_name: Test Consumer
  description: Test token consumer
  version: 1.0.0
  engine: ^2.0
  icon: icon.svg
contracts:
  usdc:
    addresses: {{ base: "{address}" }}
tokens:
  usdc: aomi/tokens
"#
        ));
        let (result, ok) = core(&["check", path(guest.path()), "--registry", path(&tar)]);
        assert_eq!(ok, expected, "{result}");
        if !expected {
            assert!(result.to_string().contains(address), "{result}");
        }
    }
}
