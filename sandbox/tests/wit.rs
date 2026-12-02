//! The sandbox links the SDK's own contract: `wit/` is a link to `../sdk/wit`, so one copy
//! exists. `sdk/tests/wit.rs` pins its digest; this test pins that the link stays a link.

use std::path::Path;

#[test]
fn wit_is_the_sdk_copy() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ours = std::fs::canonicalize(root.join("wit")).unwrap();
    let sdk = std::fs::canonicalize(root.join("../sdk/wit")).unwrap();
    assert_eq!(ours, sdk, "sandbox/wit must stay a link to sdk/wit");
}
