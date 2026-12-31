//! `aomi-build-core test`: the SDK's two example packages' fixture cases on
//! their built components in the real sandbox, and the runner's own
//! strictness on varied copies of them.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use tempfile::TempDir;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/..");

/// Runs the binary; its one JSON line and whether it exited 0.
fn core(args: &[&str]) -> (Value, bool) {
    let out = Command::new(env!("CARGO_BIN_EXE_aomi-build-core"))
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1, "one JSON object: {stdout}");
    let value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("{e}: {stdout:?} {}", String::from_utf8_lossy(&out.stderr)));
    (value, out.status.success())
}

/// An example's folder and its component, built from it (`sandbox/tests/fixtures`).
fn example(name: &str) -> (PathBuf, PathBuf) {
    let root = Path::new(ROOT);
    (
        root.join("sdk/examples").join(name),
        root.join("sandbox/tests/fixtures")
            .join(format!("{}.wasm", name.replace('-', "_"))),
    )
}

fn test(folder: &Path, wasm: &Path, extra: &[&str]) -> (Value, bool) {
    let mut args = vec![
        "test",
        folder.to_str().unwrap(),
        "--wasm",
        wasm.to_str().unwrap(),
    ];
    args.extend(extra);
    core(&args)
}

/// A copy of `hello-reader` whose case `case` is `vary`'d.
fn varied(case: &str, vary: impl FnOnce(&mut Value)) -> (TempDir, PathBuf) {
    let (folder, wasm) = example("hello-reader");
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("fixtures")).unwrap();
    for file in ["aomi.yaml", "icon.svg"] {
        std::fs::copy(folder.join(file), dir.path().join(file)).unwrap();
    }
    for entry in std::fs::read_dir(folder.join("fixtures")).unwrap() {
        let path = entry.unwrap().path();
        std::fs::copy(
            &path,
            dir.path().join("fixtures").join(path.file_name().unwrap()),
        )
        .unwrap();
    }
    let path = dir.path().join("fixtures").join(format!("{case}.json"));
    let mut value: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    vary(&mut value);
    std::fs::write(&path, value.to_string()).unwrap();
    (dir, wasm)
}

fn names(report: &Value, result: &str) -> Vec<String> {
    let cases = report["cases"].as_array().unwrap();
    (cases.iter())
        .filter(|c| c["result"] == result)
        .map(|c| c["case"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn both_example_packages_pass_in_the_sandbox() {
    for (name, cases) in [
        ("hello-reader", ["no-coins", "price", "upstream-500"]),
        ("keyed-header", ["missing-key", "price", "upstream-429"]),
    ] {
        let (folder, wasm) = example(name);
        let (report, ok) = test(&folder, &wasm, &[]);
        assert!(ok, "{report}");
        assert_eq!(report["package"], name);
        assert_eq!(
            (report["passed"].as_u64(), report["failed"].as_u64()),
            (Some(3), Some(0))
        );
        assert_eq!(names(&report, "pass"), cases);
        assert!(report.get("error").is_none());
        assert!(
            !report["host_checks"]["publish"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn a_request_the_case_does_not_record_fails_it() {
    let (dir, wasm) = varied("price", |case| {
        case["exchanges"][0]["request"]["path"] = json!("/prices/current/coingecko:bitcoin");
    });
    let (report, ok) = test(dir.path(), &wasm, &[]);
    assert!(!ok);
    assert_eq!(report["error"]["code"], "fixtures_failed");
    assert_eq!(report["error"]["message"], "1 of 3 cases failed: price");
    assert_eq!(names(&report, "fail"), ["price"]);
    let message = report["cases"][1]["message"].as_str().unwrap();
    assert!(message.starts_with("unexpected requests: "), "{message}");
}

#[test]
fn an_unused_chain_reply_or_another_outcome_fails() {
    let (dir, wasm) = varied("no-coins", |case| {
        case["evm_reads"] = json!([{
            "chain_id": 8453, "view": "latest", "method": "eth_blockNumber",
            "params": [], "result": "0x1"
        }]);
    });
    let (report, ok) = test(dir.path(), &wasm, &["--case", "no-coins"]);
    assert!(!ok);
    let message = report["cases"][0]["message"].as_str().unwrap();
    assert!(
        message.starts_with("expected chain call not made: evm read chain 8453"),
        "{message}"
    );

    let (dir, wasm) = varied("no-coins", |case| {
        case["expect"] = json!({ "error": "other" })
    });
    let (report, _) = test(dir.path(), &wasm, &["--case", "no-coins"]);
    let message = report["cases"][0]["message"].as_str().unwrap();
    assert!(
        message.starts_with(r#"expected {"error":"other"}, got error [invalid_args]"#),
        "{message}"
    );
}

#[test]
fn a_host_off_the_allowlist_is_refused_by_the_sandbox() {
    let (dir, wasm) = varied("price", |case| {
        case["unlisted"] = json!(["coins.llama.fi"]);
        case["exchanges"] = json!([]);
        case["expect"] = json!({ "refused": "http_host_not_allowed" });
    });
    let (report, ok) = test(dir.path(), &wasm, &["--case", "price"]);
    assert!(ok, "{report}");
}

#[test]
fn a_component_without_cases_still_checks_its_description() {
    let (folder, wasm) = example("hello-reader");
    let dir = tempfile::tempdir().unwrap();
    for file in ["aomi.yaml", "icon.svg"] {
        std::fs::copy(folder.join(file), dir.path().join(file)).unwrap();
    }
    let (report, ok) = test(dir.path(), &wasm, &[]);
    assert!(ok, "{report}");
    assert_eq!(report["cases"], json!([]));
}

#[test]
fn describe_cannot_reach_an_allowed_host_even_without_cases() {
    let dir = tempfile::tempdir().unwrap();
    let (folder, _) = example("hello-reader");
    let manifest = std::fs::read_to_string(folder.join("aomi.yaml"))
        .unwrap()
        .replace("coins.llama.fi", "describe.invalid");
    std::fs::write(dir.path().join("aomi.yaml"), manifest).unwrap();
    std::fs::copy(folder.join("icon.svg"), dir.path().join("icon.svg")).unwrap();
    let wasm = Path::new(ROOT).join("sandbox/tests/fixtures/describe-http.wasm");
    for with_case in [false, true] {
        if with_case {
            std::fs::create_dir(dir.path().join("fixtures")).unwrap();
            std::fs::copy(
                folder.join("fixtures/price.json"),
                dir.path().join("fixtures/price.json"),
            )
            .unwrap();
        }
        let (report, ok) = test(dir.path(), &wasm, &[]);
        assert!(!ok, "{report}");
        assert_eq!(report["error"]["code"], "tools_invalid", "{report}");
        assert_eq!(
            report["error"]["message"],
            "[http_host_not_allowed] describe.invalid has no loopback fixture endpoint"
        );
    }
}

#[test]
fn cases_are_chosen_by_name() {
    let (folder, wasm) = example("hello-reader");
    let (report, ok) = test(&folder, &wasm, &["--case", "price", "--case", "no-coins"]);
    assert!(ok, "{report}");
    assert_eq!(names(&report, "pass"), ["no-coins", "price"]);
    let (report, ok) = test(&folder, &wasm, &["--case", "nope"]);
    assert!(!ok);
    assert_eq!(report["error"]["code"], "fixture_invalid");
    assert!(report.get("cases").is_none());
}

#[test]
fn a_text_only_package_with_cases_is_refused() {
    let (dir, _) = varied("price", |_| {});
    let (report, ok) = core(&["test", dir.path().to_str().unwrap()]);
    assert!(!ok);
    assert_eq!(report["error"]["code"], "fixture_invalid", "{report}");
    std::fs::remove_dir_all(dir.path().join("fixtures")).unwrap();
    let (report, ok) = core(&["test", dir.path().to_str().unwrap()]);
    assert!(ok, "{report}");
    assert_eq!(report["passed"], 0);
}

#[test]
fn pipeline_tests_the_persisted_bytes_and_preserves_them_on_failure() {
    let (folder, wasm) = example("hello-reader");
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("release.tar");
    let build = |folder: &Path, extra: &[&str]| {
        let mut args = vec![
            "build",
            "--dir",
            folder.to_str().unwrap(),
            "--wasm",
            wasm.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ];
        args.extend(extra);
        core(&args)
    };
    let (report, ok) = build(&folder, &[]);
    assert!(ok, "{report}");
    let bytes = std::fs::read(&out).unwrap();
    let bundle = aomi_spec::Bundle::from_tar(&bytes, &aomi_spec::LocalCatalogue).unwrap();
    assert_eq!(report["tests"]["digest"], bundle.digest());
    assert_eq!(report["digest"], bundle.digest());
    assert_eq!(report["tests"]["passed"], 3);
    let (bad, _) = varied("no-coins", |case| case["expect"] = json!({"error":"other"}));
    let (report, ok) = build(bad.path(), &[]);
    assert!(!ok, "{report}");
    assert_eq!(report["error"]["code"], "fixtures_failed");
    assert_eq!(std::fs::read(&out).unwrap(), bytes);
    let (report, ok) = build(bad.path(), &["--pack-only"]);
    assert!(ok, "{report}");
    assert!(report.get("tests").is_none());
}

#[test]
fn draft_and_directory_emit_the_same_skill_bundle() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let draft = dir.path().join("draft.tar");
    let local = dir.path().join("local.tar");
    let mut child = Command::new(env!("CARGO_BIN_EXE_aomi-build-core"))
        .args(["build", "--draft", "-", "--offline", "--out"])
        .arg(&draft)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(),"{}",json!({"publisher":"builder","name":"ticker","version":"1.0.0","description":"Inspect prices","skill":"Read the price."})).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    let bytes = std::fs::read(draft).unwrap();
    let folder = dir.path().join("ticker");
    tar::Archive::new(&bytes[..]).unpack(&folder).unwrap();
    let (report, ok) = core(&[
        "build",
        "--dir",
        folder.to_str().unwrap(),
        "--out",
        local.to_str().unwrap(),
    ]);
    assert!(ok, "{report}");
    assert_eq!(report["tests"]["passed"], 0);
    assert_eq!(bytes, std::fs::read(local).unwrap());
}
