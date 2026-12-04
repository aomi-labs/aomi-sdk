//! The binary, run as the TypeScript CLI runs it, against the registry calls
//! the Manager makes at publish.

use std::path::Path;
use std::process::Command;

use aomi_sandbox::Sandbox;
use aomi_spec::{BuiltBy, Bundle, EvaluatorIds, Provenance, TokenRegistry};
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

/// `core`, without the `untitled` list and `coverage` line `check` adds
/// beside the release (the server's publish answer has neither).
fn checked(args: &[&str]) -> (Value, bool) {
    let (mut value, ok) = core(args);
    if let Some(object) = value.as_object_mut() {
        object.remove("untitled");
        object.remove("coverage");
    }
    (value, ok)
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(FIXTURES).join(name)).unwrap()
}

/// The `hello_reader` package folder with `toml` as its manifest, a file
/// the bundle leaves out, and no component: it is built elsewhere.
fn folder(toml: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("aomi.toml"), toml).unwrap();
    std::fs::write(dir.path().join("icon.svg"), fixture("icon.svg")).unwrap();
    std::fs::write(dir.path().join("README.md"), "not shipped").unwrap();
    dir
}

fn hello() -> String {
    String::from_utf8(fixture("hello_reader.aomi.toml")).unwrap()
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
/// it imports `types` only and predates the SDK mark.
fn hello_provenance() -> Vec<u8> {
    Provenance {
        interfaces: vec!["aomi:package/types@1.0.0".into()],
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
    let checked = match Bundle::from_tar(tar, &EvaluatorIds) {
        Ok(bundle) => bundle
            .check(&Sandbox::new().unwrap(), "local", &TokenRegistry::default())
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
        "[package]\n",
        "[package]\ndisplay_name = \"A name that is far longer than forty characters\"\n",
    );
    let next_world = hello().replace("engine = \"^1.0\"", "engine = \"^2.0\"");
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
            ("aomi.toml", toml.as_bytes()),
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
        let (local, ok) = checked(&["check", path(&file)]);
        assert_eq!(local, server, "{case}");
        assert_eq!(ok, server.get("release").is_some(), "{case}");
    }

    // A folder checks as the bundle it packs to.
    let package = folder(&hello());
    let component = dir.path().join("built.wasm");
    std::fs::write(&component, &wasm).unwrap();
    let (local, ok) = core(&["check", path(package.path()), "--wasm", path(&component)]);
    assert!(ok, "{local}");
    // Beside the release, what a person would see untitled.
    assert_eq!(local["untitled"], json!(["[tools.price] title"]), "{local}");
    assert_eq!(
        local["coverage"], "no title: [tools.price] title",
        "{local}"
    );
    let local = json!({ "release": local["release"] });
    let tar = upload(&[
        ("aomi.toml", hello().as_bytes()),
        ("package.wasm", &wasm),
        ("icon.svg", &icon),
        ("provenance.json", &provenance),
    ]);
    assert_eq!(local, manager_publish(&tar).await);
    assert_eq!(local["release"]["tools"][0]["name"], "price", "{local}");
    assert_eq!(local["release"]["version"], "1.0.0", "{local}");
    assert_eq!(local["release"]["engine"], "^1.0", "{local}");
    assert_eq!(
        local["release"]["provenance"]["interfaces"],
        json!(["aomi:package/types@1.0.0"]),
        "{local}"
    );
    // An upload without provenance (an older packer) is refused alike.
    let tar = upload(&[
        ("aomi.toml", hello().as_bytes()),
        ("package.wasm", &wasm),
        ("icon.svg", &icon),
    ]);
    let server = manager_publish(&tar).await;
    assert_eq!(server["error"]["code"], "provenance_invalid", "{server}");
    std::fs::write(dir.path().join("upload.tar"), &tar).unwrap();
    assert_eq!(
        checked(&["check", path(&dir.path().join("upload.tar"))]).0,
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
    let declared = hello().replace("engine = ", &format!("guards = \"{prepared}\"\nengine = "));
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
            ("aomi.toml", hello().as_bytes()),
            ("package.wasm", &wasm),
            ("icon.svg", &icon),
            ("provenance.json", &hello_provenance()),
        ]),
        &EvaluatorIds,
    )
    .unwrap();
    assert_eq!(bytes, repacked.bytes());
    assert_eq!(packed["digest"], hex(&bytes));
    assert_eq!(packed["package"], "hello-reader");
    assert_eq!(packed["version"], "1.0.0");
    assert_eq!(packed["engine"], "^1.0");
    assert_eq!(packed["size"], bytes.len());
    let provenance: Provenance = serde_json::from_value(packed["provenance"].clone()).unwrap();
    assert_eq!(provenance.bytes(), hello_provenance());

    // An engine the component's imports fall outside is refused at pack.
    let narrow = folder(&hello().replace("engine = \"^1.0\"", "engine = \"^1.1\""));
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
            "message": "the component imports aomi:package/types@1.0.0, which engine ^1.1 does not allow",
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
    let release = Bundle::pack(package.path(), None, &EvaluatorIds, &BuiltBy::spec()).unwrap();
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
fn onchain_add_from_file() {
    // Listed chains take each new one.
    let package = folder(&hello().replace(
        "engine = \"^1.0\"",
        "engine = \"^1.0\"\nchains = [\"ethereum\"]",
    ));
    let dir = package.path();
    let abi = json!([
        { "type": "function", "name": "supply", "stateMutability": "nonpayable",
          "inputs": [{ "name": "asset", "type": "address" }, { "name": "amount", "type": "uint256" }],
          "outputs": [] },
        { "type": "function", "name": "supply", "stateMutability": "nonpayable",
          "inputs": [{ "name": "amount", "type": "uint256" }], "outputs": [] },
        { "type": "event", "name": "Supply", "anonymous": false, "inputs": [] }
    ]);
    let file = dir.join("pool-abi.json");
    std::fs::write(&file, abi.to_string()).unwrap();

    let (added, ok) = core(&[
        "onchain",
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
    // Trimmed to its functions.
    let written: Value =
        serde_json::from_slice(&std::fs::read(dir.join("abi/pool.json")).unwrap()).unwrap();
    assert_eq!(written, json!(abi.as_array().unwrap()[..2]));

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
        "onchain",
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
        "onchain",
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
    let manifest = std::fs::read_to_string(dir.join("aomi.toml")).unwrap();
    assert!(
        manifest.contains("chains = [\"ethereum\", \"solana\", \"base\"]"),
        "{manifest}"
    );
    // An ABI with no function is refused, also as human-readable lines.
    let empty = dir.join("empty.json");
    for abi in [json!([]), json!(["event Supply()"])] {
        std::fs::write(&empty, abi.to_string()).unwrap();
        let (refused, ok) = core(&[
            "onchain",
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
        "onchain",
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
        "onchain",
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
fn onchain_add_writes_onchain_stub() {
    let package = folder(&hello());
    let dir = package.path();
    let aave = Path::new(env!("CARGO_MANIFEST_DIR")).join("../spec/tests/fixtures/aave/abi");
    let add = |label: &str, abi: &str, addresses: &[&str]| {
        let file = aave.join(abi);
        let mut args = vec![
            "onchain",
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
    let manifest = std::fs::read_to_string(dir.join("aomi.toml")).unwrap();
    // Unlisted chains stay implicit: the address keys (D19).
    assert!(!manifest.contains("chains ="), "{manifest}");
    for line in [
        "[onchain.pool]\naddress = { base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\", ethereum = \"0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2\" }\n",
        "# write = [\"borrow\", \"repay\", \"repayWithATokens\", \"setUserUseReserveAsCollateral\", \"supply\", \"withdraw\"]\n",
        "# [onchain.pool.check]\n# borrow = { onBehalfOf = \"$wallet\" }\n# repay = { onBehalfOf = \"$wallet\" }\n# supply = { onBehalfOf = \"$wallet\" }\n# withdraw = { to = \"$wallet\" }\n",
    ] {
        assert!(manifest.contains(line), "{line}\n{manifest}");
    }
    let bundle = Bundle::pack(dir, None, &EvaluatorIds, &BuiltBy::spec()).unwrap();
    assert!(
        bundle.descriptor().unwrap().contracts["pool"]
            .writes
            .is_empty()
    );

    // A token's calls have no check to propose: the spender declares its
    // approval, and its transfers pay anyone.
    let marked = manifest.replace(
        "ethereum = \"0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2\" }\n",
        "ethereum = \"0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2\" }\napproval_spender = true\n",
    );
    std::fs::write(dir.join("aomi.toml"), marked).unwrap();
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
    let manifest = std::fs::read_to_string(dir.join("aomi.toml")).unwrap();
    assert!(!manifest.contains("[onchain.usdc.check]"), "{manifest}");

    // The author confirms every proposal.
    let confirmed: String = manifest
        .lines()
        .map(|line| match line.strip_prefix("# ") {
            Some(rest) if rest.contains(" = ") || rest.starts_with('[') => format!("{rest}\n"),
            _ => format!("{line}\n"),
        })
        .collect();
    std::fs::write(dir.join("aomi.toml"), confirmed).unwrap();
    let bundle = Bundle::pack(dir, None, &EvaluatorIds, &BuiltBy::spec()).unwrap();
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
    let manifest = std::fs::read_to_string(dir.join("aomi.toml")).unwrap();
    assert!(!manifest.contains("chains ="), "{manifest}");
    let bundle = Bundle::pack(dir, None, &EvaluatorIds, &BuiltBy::spec()).unwrap();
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
        dir.join("aomi.toml"),
        "[project]\npublisher = \"alice\"\n\n[[packages]]\npath = \"packages/hello\"\n\n[[packages]]\npath = \"packages/broken\"\n",
    )
    .unwrap();
    for (name, toml) in [
        ("hello", hello()),
        (
            "broken",
            hello().replace("engine = \"^1.0\"", "engine = \"^7.0\""),
        ),
    ] {
        let package = dir.join("packages").join(name);
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("aomi.toml"), toml).unwrap();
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

#[test]
fn doctor_warns_about_untitled_writes() {
    let dir = tempfile::tempdir().unwrap();
    let abi = r#"[{"type":"function","name":"supply","stateMutability":"nonpayable","inputs":[{"name":"asset","type":"address"}],"outputs":[]}]"#;
    let toml = "[package]\nname = \"lend\"\ndescription = \"Lend.\"\nversion = \"1.0.0\"\nengine = \"^1.0\"\n[onchain.pool]\naddress = { base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\nwrite = [\"supply\"]\n";
    let package = dir.path().join("lend");
    std::fs::create_dir_all(package.join("abi")).unwrap();
    std::fs::write(package.join("abi/pool.json"), abi).unwrap();
    std::fs::write(package.join("aomi.toml"), toml).unwrap();
    let (report, _) = core(&["doctor", path(&package)]);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(
        report["findings"],
        json!([{ "level": "warn", "subject": ".", "message": "no title: [onchain.pool] write supply" }])
    );
    let titled = format!("{toml}[onchain.pool.title]\nsupply = \"Supply {{asset}}\"\n");
    std::fs::write(package.join("aomi.toml"), titled).unwrap();
    assert_eq!(core(&["doctor", path(&package)]).0["findings"], json!([]));
}

/// An instructions-only package, like `aomi/erc20`: it checks and packs with
/// no component. The official packages are checked in their own repo's CI.
#[test]
fn a_text_only_package_packs_without_wasm() {
    let package = tempfile::tempdir().unwrap();
    std::fs::write(
        package.path().join("aomi.toml"),
        r#"[package]
name = "tokens"
display_name = "Tokens"
description = "Token calls on any EVM chain."
version = "0.3.0"
engine = "^1.0"
chains = ["evm"]
tags = ["wallet"]
skills = [{ id = "tokens", path = "skills/tokens.md", description = "Token calls on any EVM chain." }]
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
    assert_eq!(checked["release"]["engine"], "^1.0");
    assert_eq!(checked["release"]["contract"], 1);
    assert_eq!(
        serde_json::from_value::<Provenance>(checked["release"]["provenance"].clone()).unwrap(),
        built_by(),
        "text-only: no SDK, no interfaces"
    );
    let out = package.path().join("tokens.tar");
    let (packed, ok) = core(&["pack", path(package.path()), "--out", path(&out)]);
    assert!(ok, "{packed}");
    let bundle = Bundle::from_tar(&std::fs::read(&out).unwrap(), &EvaluatorIds).unwrap();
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
    let toml = package.path().join("aomi.toml");
    let text = std::fs::read_to_string(&toml).unwrap();
    let line = "description = \"Token calls on any EVM chain.\"\n";
    std::fs::write(&toml, text.replace(line, "")).unwrap();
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
            "onchain",
            "add",
            label,
            "--lookup",
            path(&file),
            "--package",
            path(dir),
        ]);
        assert!(ok, "{added}");
        let manifest = std::fs::read_to_string(dir.join("aomi.toml")).unwrap();
        if let Some(reference) = answer
            .pointer("/contracts/0/reference")
            .or(answer.pointer("/programs/0/reference"))
        {
            let reference = reference.as_str().unwrap();
            assert!(reference.starts_with(&format!("[onchain.{label}]\n")));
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
    assert_eq!(names, [json!("approve"), json!("balanceOf")]);
    let bundle = Bundle::pack(dir, None, &EvaluatorIds, &BuiltBy::spec()).unwrap();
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

/// The registry's Aave fixture: two contracts and a token under `[onchain]`.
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
    let toml = std::fs::read_to_string(dir.join("packages/lend-kit/aomi.toml")).unwrap();
    assert!(
        toml.contains("\nversion = \"0.1.0\"\nengine = \"^1.0\"\n"),
        "{toml}"
    );
    let schema = toml
        .lines()
        .next()
        .unwrap()
        .strip_prefix("#:schema ")
        .unwrap();
    // The line points at the schema copy, relative to the package's file.
    let copy = std::fs::read_to_string(dir.join("packages/lend-kit").join(schema)).unwrap();
    let copy: Value = serde_json::from_str(&copy).unwrap();
    assert_eq!(copy, aomi_spec::PackageManifest::schema());
    assert_eq!(
        std::fs::read_to_string(dir.join("aomi.toml")).unwrap(),
        "[project]\npublisher = \"alice\"\n\n[[packages]]\npath = \"packages/lend-kit\"\n"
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
                { "path": "packages/prices", "package": "prices" },
                { "path": "packages/quotes", "package": "quotes" },
            ],
            "agents": [{ "name": "desk", "voice": "agents/desk.md" }],
        })
    );
    let root = std::fs::read_to_string(dir.join("aomi.toml")).unwrap();
    assert!(
        root.contains("packages = [\"alice/prices\", \"alice/quotes\"]"),
        "{root}"
    );
    assert_eq!(findings(dir)["ok"], true, "{}", findings(dir));
    let (again, ok) = core(&["new", "agent", "desk", "--root", path(dir)]);
    assert!(!ok && again["error"]["code"] == "agent_exists", "{again}");

    // A package that does not read is named in the listing, not fatal.
    std::fs::write(dir.join("packages/quotes/aomi.toml"), "[package]\n").unwrap();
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
        "aomi.toml",
        "abi/pool.json",
        "abi/gateway.json",
        "abi/usdc.json",
    ] {
        std::fs::copy(Path::new(AAVE).join(file), package.join(file)).unwrap();
    }
    let (made, ok) = core(&["gen", path(&package)]);
    assert!(ok, "{made}");

    let out = dir.path().join("aave.tar");
    assert!(core(&["pack", path(&package), "--out", path(&out)]).1);
    let bundle = Bundle::from_tar(&std::fs::read(&out).unwrap(), &EvaluatorIds).unwrap();
    let packed = bundle.member("descriptor.json").unwrap();
    let generated = std::fs::read(package.join("generated/descriptor.json")).unwrap();
    assert_eq!(generated, packed);
    let types = std::fs::read_to_string(package.join("generated/onchain.ts")).unwrap();
    let body = types
        .split_once("export const onchain = ")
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

    // The doctor names a stale copy once `[onchain]` changes.
    let stale = |dir: &Path| {
        let report = findings(dir);
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["message"].as_str().unwrap().contains("stale"))
    };
    assert!(!stale(&package));
    let toml = std::fs::read_to_string(package.join("aomi.toml")).unwrap();
    std::fs::write(
        package.join("aomi.toml"),
        toml.replace(
            "approval_spender = true\nnative_value",
            "approval_spender = false\nnative_value",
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
        !ok && refused["error"]["code"] == "onchain_missing",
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
    for file in ["aomi.toml", "icon.svg"] {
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
    // Built before the SDK mark: no SDK version in its provenance.
    assert_eq!(checked["release"]["version"], "1.0.0", "{checked}");
    assert!(
        checked["release"]["provenance"].get("sdk").is_none(),
        "{checked}"
    );

    let bundle = Bundle::from_tar(&std::fs::read(&out).unwrap(), &EvaluatorIds).unwrap();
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
    let manifest = "[package]\nname='reader'\ndescription='Reads chains'\nversion='1.0.0'\nengine='^1'\nchains=['svm']\n[capabilities]\ntransactions=['svm']";
    std::fs::write(package.join("aomi.toml"), manifest).unwrap();
    let root = "[project]\npublisher='alice'\n[[packages]]\npath='reader'\n[[agents]]\nname='demo'\ndisplay_name='Demo'\nmodel_cost='builder'\naudience='public'\nchains=['evm', 'solana']\n[agents.wallet_rules]\nfamilies=['svm']";
    std::fs::write(dir.path().join("aomi.toml"), root).unwrap();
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
        package.join("aomi.toml"),
        manifest.replace("chains=['svm']", "chains=['svm:*']"),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("aomi.toml"),
        root.split("chains=['evm'").next().unwrap(),
    )
    .unwrap();
    let (report, _) = core(&["doctor", path(dir.path())]);
    assert_eq!(report, json!({"ok": true, "findings": []}));
}

#[test]
fn onchain_checks_take_lists_nonzero_warnings_and_tuple_fields() {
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
        r#"{}
[onchain.router]
address = {{ base = "{ROUTER}" }}
write = ["swap"]

[onchain.router.check]
swap = {{ "desc.dstReceiver" = "$wallet", mode = [1, 2], "routes.factory" = ["{FACTORY}", "{OTHER_FACTORY}"] }}

[onchain.router.warn]
swap = {{ "desc.minReturnAmount" = "$nonzero" }}
"#,
        hello()
    );
    let package = folder(&toml);
    std::fs::create_dir(package.path().join("abi")).unwrap();
    std::fs::write(package.path().join("abi/router.json"), abi.to_string()).unwrap();
    let bundle = Bundle::pack(package.path(), None, &EvaluatorIds, &BuiltBy::spec()).unwrap();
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
            .filter(|check| !check.holds(&values, Some(wallet)))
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
            toml.replace("mode = [1, 2]", r#"mode = ["nope"]"#),
            r#""nope" is not a uint8"#,
        ),
        (
            toml.replace("mode = [1, 2]", "mode = []"),
            "an empty list allows nothing",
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
            format!("{toml}\n[onchain.router.title]\nswap = \"Swap {{desc.dstReceiver}}\""),
            "must name a top-level argument",
        ),
        (
            format!("{toml}\n[onchain.nonzero]\naddress = {{ base = \"{ROUTER}\" }}"),
            "nonzero is reserved",
        ),
    ] {
        std::fs::write(package.path().join("aomi.toml"), invalid).unwrap();
        let Err(error) = Bundle::pack(package.path(), None, &EvaluatorIds, &BuiltBy::spec()) else {
            panic!("expected {message}");
        };
        assert!(format!("{error:#}").contains(message), "{error:#}");
    }
}

/// RV-SDK2 9: `check` holds token entries against the registry, never
/// skipping them; `test` reads `--tokens` the same way (TD-SDK9).
#[test]
fn check_and_test_need_the_registry_for_token_entries() {
    let package = |name: &str, token: &str| {
        let dir = tempfile::tempdir().unwrap();
        let toml = format!(
            "[package]\nname = \"{name}\"\ndescription = \"Coins.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"base\"]\nskills = [{{ id = \"coin\", path = \"skills/coin.md\", description = \"Coin.\" }}]\n{token}"
        );
        std::fs::write(dir.path().join("aomi.toml"), toml).unwrap();
        std::fs::create_dir_all(dir.path().join("skills")).unwrap();
        std::fs::write(dir.path().join("skills/coin.md"), "Coins.").unwrap();
        dir
    };
    let tokens = package(
        "tokens",
        "[onchain.usdc]\naddress = { base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }\ntoken = { symbol = \"USDC\", name = \"USD Coin\", decimals = 6 }\n",
    );
    let coin = package(
        "coin",
        "[onchain.coin]\naddress = { base = \"0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB\" }\ntoken = { symbol = \"USDC\", name = \"Mine\", decimals = 6 }\n",
    );
    for command in ["check", "test"] {
        let (refused, ok) = core(&[command, path(coin.path())]);
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(!ok, "{refused}");
        for says in ["none was given", "Build API", "offline, pass --tokens"] {
            assert!(message.contains(says), "{says}: {message}");
        }
        let (refused, ok) = core(&[command, path(coin.path()), "--tokens", path(tokens.path())]);
        assert!(
            !ok && refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("reads as"),
            "{refused}"
        );
        // RV-SDK3 (RV-SDK2 9): the native coins are the SDK's, here as on the
        // host.
        let ether = package(
            "ether",
            "[onchain.coin]\naddress = { base = \"0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB\" }\ntoken = { symbol = \"ETH\", name = \"Mine\", decimals = 18 }\n",
        );
        let (refused, ok) = core(&[command, path(ether.path()), "--tokens", path(tokens.path())]);
        assert!(
            !ok && refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("native coin ETH"),
            "{refused}"
        );
        // The registry passes against itself; a package without tokens needs none.
        let (checked, ok) = core(&[
            command,
            path(tokens.path()),
            "--tokens",
            path(tokens.path()),
        ]);
        assert!(ok, "{checked}");
        if command == "check" {
            assert_eq!(checked["untitled"], json!([]), "{checked}");
            assert_eq!(checked["coverage"], "all titled", "{checked}");
        }
        let plain = package("plain", "");
        let (checked, ok) = core(&[command, path(plain.path())]);
        assert!(ok, "{checked}");
    }
}

/// RV-SDK-DOCS 1: a Rust package folder checked without its component would
/// pack as text-only and list none of its tools, reading `all titled` while
/// a compiled tool has no title. `check`, `pack` and `test` refuse it; with
/// the component, every tool it lists is covered.
#[test]
fn a_rust_package_is_never_checked_without_its_component() {
    let package = folder(&hello());
    let out = package.path().join("out.tar");
    // Cargo reads the legacy `[project]` header as `[package]`.
    for header in ["package", "project"] {
        std::fs::write(
            package.path().join("Cargo.toml"),
            format!("[{header}]\nname = \"hello-reader\"\n"),
        )
        .unwrap();
        for args in [
            vec!["check", path(package.path())],
            vec!["pack", path(package.path()), "--out", path(&out)],
            vec!["test", path(package.path())],
        ] {
            let (refused, ok) = core(&args);
            assert!(!ok, "{args:?}: {refused}");
            assert_eq!(
                refused["error"]["code"], "component_missing",
                "{args:?}: {refused}"
            );
            let message = refused["error"]["message"].as_str().unwrap();
            for says in ["Cargo.toml", "--wasm", "aomi build pack"] {
                assert!(message.contains(says), "{says}: {message}");
            }
        }
    }
    let wasm = Path::new(FIXTURES).join("hello_reader.wasm");
    let (checked, ok) = core(&["check", path(package.path()), "--wasm", path(&wasm)]);
    assert!(ok, "{checked}");
    assert_eq!(
        checked["untitled"],
        json!(["[tools.price] title"]),
        "{checked}"
    );
    assert_eq!(
        checked["coverage"], "no title: [tools.price] title",
        "{checked}"
    );
}

/// RV-SDK10 2: a virtual workspace `Cargo.toml` (no `[package]`) beside a
/// text-only package defines no crate, so `check`, `pack` and `test` read
/// the folder as text-only rather than asking for a component.
#[test]
fn a_virtual_workspace_manifest_is_not_a_rust_package() {
    let package = folder(&hello());
    std::fs::write(
        package.path().join("Cargo.toml"),
        "[workspace]\nmembers = []\n",
    )
    .unwrap();
    let out = package.path().join("out.tar");
    for args in [
        vec!["check", path(package.path())],
        vec!["pack", path(package.path()), "--out", path(&out)],
        vec!["test", path(package.path())],
    ] {
        let (report, ok) = core(&args);
        assert!(ok, "{args:?}: {report}");
    }
}

/// RV-SDK-DOCS 1: a `--tokens` registry with no owned token deployments
/// (a wrong path, an ordinary package) would leave every name unchecked.
#[test]
fn a_registry_without_tokens_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let registry = dir.path().join("tokens");
    std::fs::create_dir_all(registry.join("skills")).unwrap();
    std::fs::write(registry.join("skills/t.md"), "T.").unwrap();
    std::fs::write(
        registry.join("aomi.toml"),
        "[package]\nname = \"tokens\"\ndescription = \"T.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"base\"]\nskills = [{ id = \"t\", path = \"skills/t.md\", description = \"T.\" }]\n[onchain.pool]\naddress = { base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }\n",
    )
    .unwrap();
    let plain = folder(&hello());
    let wasm = Path::new(FIXTURES).join("hello_reader.wasm");
    for command in ["check", "test"] {
        let (refused, ok) = core(&[
            command,
            path(plain.path()),
            "--wasm",
            path(&wasm),
            "--tokens",
            path(&registry),
        ]);
        assert!(!ok, "{command}: {refused}");
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("no token deployments"),
            "{command}: {message}"
        );
    }
}
