//! The committed `aomi.schema.json` (for editors, through `#:schema`) is the
//! one the Rust types generate.

use aomi_spec::PackageManifest;
use serde_json::Value;

const SCHEMA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/aomi.schema.json");

/// The committed `aomi.schema.json` is the one the Rust types generate. On a
/// difference the test writes the new schema for review and fails. Schemas are
/// compared as values: a workspace build can turn on `serde_json`'s
/// `preserve_order`, which changes key order and nothing else.
#[test]
fn schema_matches_types() {
    let generated = PackageManifest::schema();
    let committed = std::fs::read_to_string(SCHEMA).unwrap_or_default();
    if serde_json::from_str::<Value>(&committed).ok().as_ref() != Some(&generated) {
        let generated = serde_json::to_string_pretty(&generated).unwrap() + "\n";
        std::fs::write(SCHEMA, generated).unwrap();
        panic!("aomi.schema.json was stale; rewrote it, review and commit it");
    }
    let schema: Value = serde_json::from_str(&committed).unwrap();
    // `[package] version` and `engine` are required strings; `world` is
    // gone (read only from stored releases).
    let card = &schema["definitions"]["CardInfo"];
    for key in ["version", "engine"] {
        assert_eq!(card["properties"][key]["type"], "string", "{key}");
        assert!(
            card["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|k| k == key)
        );
    }
    assert!(card["properties"].get("world").is_none());
    let secret = &schema["definitions"]["SecretSlot"];
    assert_eq!(secret["properties"]["description"]["type"], "string");
    assert!(
        !secret["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|key| key == "description")
    );
    let contract = &schema["definitions"]["Contract"];
    assert_eq!(contract["additionalProperties"], false);
    for key in [
        "address",
        "write",
        "approval_spender",
        "native_value",
        "check",
        "verify",
    ] {
        assert!(contract["properties"].get(key).is_some(), "{key}");
    }
}
