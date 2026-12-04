//! Sets `AOMI_SDK_GIT_REV` to the aomi-sdk commit this crate is built from.
//! Scaffolded packages pin that revision while aomi-sdk 8 is not on crates.io.
//!
//! It takes the first of: the `AOMI_SDK_GIT_REV` environment variable, `git
//! rev-parse HEAD` in a checkout of this repository (what the npm CLI's
//! release build and `cargo install --git` both have), and the `sha1` cargo
//! records in `.cargo_vcs_info.json` when it packages a crate. It is empty
//! when none is known.
//!
//! `build-core/build.rs` and `openapi/build.rs` are the same file; a test in
//! `openapi` keeps them identical.

use std::path::Path;
use std::process::Command;

const VAR: &str = "AOMI_SDK_GIT_REV";

fn main() {
    println!("cargo:rerun-if-env-changed={VAR}");
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let dir = Path::new(&dir);
    let rev = std::env::var(VAR)
        .ok()
        .filter(|rev| !rev.is_empty())
        .or_else(|| from_git(dir))
        .or_else(|| from_vcs_info(dir))
        .unwrap_or_default();
    assert!(
        rev.is_empty() || (rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit())),
        "{VAR} must be a full 40-character commit hash, not {rev:?}"
    );
    if rev.is_empty() {
        println!(
            "cargo:warning=no aomi-sdk commit is known: scaffolded packages will track the default branch; set {VAR}"
        );
    }
    println!("cargo:rustc-env={VAR}={rev}");
}

/// HEAD of the aomi-sdk checkout this crate sits in.
fn from_git(dir: &Path) -> Option<String> {
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    // Only aomi-sdk's own repository, not one that vendors this crate.
    let top = git(&["rev-parse", "--show-toplevel"])?;
    if !Path::new(&top).join("sdk/wit/package.wit").is_file() {
        return None;
    }
    // Rebuild when HEAD moves: a checkout, or a commit on the current branch
    // (the reflog records both). A missing file would rerun this script on
    // every build, so only those that exist are watched.
    let mut watched = ["HEAD", "logs/HEAD", "packed-refs"]
        .map(str::to_owned)
        .to_vec();
    watched.extend(git(&["symbolic-ref", "-q", "HEAD"]));
    for path in watched {
        if let Some(path) = git(&["rev-parse", "--git-path", &path]) {
            let path = dir.join(path);
            if path.is_file() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
    git(&["rev-parse", "HEAD"])
}

/// The commit cargo recorded when it packaged this crate.
fn from_vcs_info(dir: &Path) -> Option<String> {
    let path = dir.join(".cargo_vcs_info.json");
    let text = std::fs::read_to_string(&path).ok()?;
    println!("cargo:rerun-if-changed={}", path.display());
    let after = &text[text.find("\"sha1\"")? + "\"sha1\"".len()..];
    let start = after.find('"')? + 1;
    let len = after[start..].find('"')?;
    Some(after[start..start + len].to_owned())
}
