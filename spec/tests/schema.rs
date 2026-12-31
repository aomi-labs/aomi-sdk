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
    // `package.version` and `engine` are required strings; `world` is gone.
    let card = &schema["definitions"]["Package"];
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
    let names: Vec<_> = aomi_spec::CHAINS
        .iter()
        .map(|(name, ..)| *name)
        .chain(["evm:*", "svm:*"])
        .collect();
    let agent = &schema["definitions"]["AgentConfig"];
    for entry in [card, agent] {
        assert_eq!(
            entry["properties"]["chains"]["items"]["enum"],
            serde_json::json!(names)
        );
        assert_eq!(entry["properties"]["chains"]["uniqueItems"], true);
        assert!(
            !entry["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|key| key == "chains")
        );
    }
    assert!(
        schema["definitions"]["WalletRules"]["properties"]
            .get("families")
            .is_none()
    );
    assert_eq!(schema["oneOf"][0]["$ref"], "#/definitions/RootManifest");
    let secret = &schema["definitions"]["SecretSlot"];
    assert_eq!(secret["properties"]["description"]["type"], "string");
    assert!(
        !secret["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|key| key == "description")
    );
    assert_eq!(schema["oneOf"][1]["$ref"], "#/definitions/AomiYaml");
    let file = &schema["definitions"]["AomiYaml"];
    assert_eq!(file["additionalProperties"], false);
    let sections: Vec<&String> = file["properties"].as_object().unwrap().keys().collect();
    assert_eq!(
        sections,
        [
            "calls",
            "contracts",
            "package",
            "parts",
            "permissions",
            "portfolio",
            "tokens",
            "uses",
            "wallet"
        ]
    );
    let contract = &schema["definitions"]["ContractYaml"];
    assert_eq!(contract["additionalProperties"], false);
    for key in ["name", "abi", "idl", "addresses", "claim", "uses"] {
        assert!(contract["properties"].get(key).is_some(), "{key}");
    }
    // 1.x keys have moved: calls, permissions, the Tool trait.
    for key in ["address", "write", "check", "verify", "approval_spender"] {
        assert!(contract["properties"].get(key).is_none(), "{key}");
    }
}

/// Editors and the generated reference show these texts, so no property goes
/// without one, a `$ref` one included.
#[test]
fn every_property_is_described() {
    fn missing(at: &str, schema: &Value, out: &mut Vec<String>) {
        match schema {
            Value::Object(map) => {
                for (key, value) in map {
                    let at = format!("{at}/{key}");
                    if key == "properties" {
                        let properties = value.as_object().into_iter().flatten();
                        out.extend(
                            properties
                                .filter(|(_, p)| {
                                    p["description"].as_str().is_none_or(str::is_empty)
                                })
                                .map(|(name, _)| format!("{at}/{name}")),
                        );
                    }
                    missing(&at, value, out);
                }
            }
            Value::Array(items) => items.iter().for_each(|item| missing(at, item, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    missing("", &PackageManifest::schema(), &mut out);
    assert_eq!(out, Vec::<String>::new());
}
