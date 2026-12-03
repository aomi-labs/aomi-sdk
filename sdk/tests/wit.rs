//! The contract in `wit/`. The sandbox (`sandbox/wit`, a link to this folder) and every host
//! build from this one copy; the digest makes a change to it deliberate.

use sha2::{Digest, Sha256};
use std::path::Path;

/// `cd sdk/wit && find . -type f | LC_ALL=C sort | xargs sha256sum | sha256sum`
const WIT_DIGEST: &str = "2be016d0f63cb4023359aa924247ab69bbd66dc9e2ebd204cacd9d7b9fb8779a";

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
