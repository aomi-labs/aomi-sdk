//! The contract in `wit/`. The sandbox (`sandbox/wit`, a link to this folder) and every host
//! build from this one copy; the digest makes a change to it deliberate. `wit-1.1/` is the
//! frozen 1.1.0 contract the SDK builds against without feature `trace`.

use sha2::{Digest, Sha256};
use std::path::Path;

/// `cd sdk/wit && find . -type f | LC_ALL=C sort | xargs sha256sum | sha256sum`
const WIT_DIGEST: &str = "546e0aa7fbb5da6e63eaba91b50ae76abe8584e594de5c9d1ace8024bc4ed2d9";

fn files(dir: &Path, rel: &str, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = format!("{rel}/{}", entry.file_name().to_str().unwrap());
        if entry.file_type().unwrap().is_dir() {
            files(&entry.path(), &name, out);
        } else {
            out.push(name);
        }
    }
}

#[test]
fn wit_matches_the_recorded_digest() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("wit");
    let mut paths = Vec::new();
    files(&root, ".", &mut paths);
    paths.sort();
    let listing: String = paths
        .iter()
        .map(|p| {
            let bytes = std::fs::read(root.join(p)).unwrap();
            format!("{:x}  {p}\n", Sha256::digest(&bytes))
        })
        .collect();
    assert_eq!(
        format!("{:x}", Sha256::digest(listing.as_bytes())),
        WIT_DIGEST,
        "sdk/wit changed: update WIT_DIGEST on purpose (the sandbox links this copy)"
    );
}

/// 1.2.0 only added `trace`: without it, the contract is the frozen 1.1.0 copy.
#[test]
fn wit_1_1_is_wit_without_trace() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let current = std::fs::read_to_string(root.join("wit/package.wit")).unwrap();
    let (before, rest) = current.split_once("/// 1.2: ").unwrap();
    let (_, after) = rest.split_once("\n}\n\n").unwrap();
    let derived = format!("{before}{after}")
        .replace("@1.2.0;", "@1.1.0;")
        .replace("  import trace;\n", "");
    let frozen = std::fs::read_to_string(root.join("wit-1.1/package.wit")).unwrap();
    assert_eq!(derived, frozen);
}
