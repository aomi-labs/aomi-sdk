//! The tool parameter schema grammar model providers accept: the repair
//! [`normalize_tool_schema`] applies and the check
//! [`tool_schema_provider_error`] makes, shared by tool registration and
//! package publish.

use std::collections::HashSet;

use serde_json::{Value, json};

/// The argument a call names its wallet with.
pub const WALLET_ARG: &str = "wallet_id";

/// `schema` with the optional [`WALLET_ARG`] property, unless the tool
/// already has a property of that name.
pub fn with_wallet_arg(schema: Value) -> Value {
    with_wallet_arg_described(
        schema,
        "Act for this wallet from [[WALLETS]] (e.g. w_12) instead of the chat's active one. Null to use the active wallet.",
    )
}

/// Add the wallet argument with the description for this kind of tool.
pub fn with_wallet_arg_described(mut schema: Value, description: &str) -> Value {
    let Some(object) = schema.as_object_mut() else {
        return schema;
    };
    let properties = object.entry("properties").or_insert_with(|| json!({}));
    if let Some(properties) = properties.as_object_mut()
        && !properties.contains_key(WALLET_ARG)
    {
        properties.insert(
            WALLET_ARG.to_string(),
            json!({ "type": ["string", "null"], "description": description }),
        );
    }
    schema
}

fn strip_unsupported_provider_schema_keywords(schema: &mut Value, is_root: bool) {
    match schema {
        Value::Object(object) => {
            // OpenAI Responses strict-mode tool schemas support `minItems` /
            // `maxItems` for arrays, but reject `uniqueItems`.
            object.remove("uniqueItems");
            if is_root {
                // OpenAI strict tool schemas and Anthropic tool schemas reject
                // top-level composition. Runtime validators enforce these
                // cross-field invariants after the provider emits arguments.
                object.remove("anyOf");
                object.remove("oneOf");
                object.remove("allOf");
            }
            if let Some(one_of) = object.remove("oneOf") {
                // OpenAI strict mode supports `anyOf`, not `oneOf`. Our runtime
                // validators still enforce exclusivity where it matters.
                object.insert("anyOf".to_string(), one_of);
            }
            for value in object.values_mut() {
                strip_unsupported_provider_schema_keywords(value, false);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_unsupported_provider_schema_keywords(item, false);
            }
        }
        _ => {}
    }
}

fn describe_schema_combinator(name: &str, value: &Value) -> Option<String> {
    let variants = value.as_array()?;
    let clauses = variants
        .iter()
        .filter_map(|variant| {
            let required = variant.get("required")?.as_array()?;
            let fields = required
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>();
            if fields.is_empty() {
                None
            } else {
                Some(format!("requires {}", fields.join(" and ")))
            }
        })
        .collect::<Vec<_>>();

    if clauses.is_empty() {
        Some(format!(
            "Schema originally declared a top-level {name}; runtime validation still applies."
        ))
    } else {
        Some(format!(
            "Schema alternatives from top-level {name}: {}.",
            clauses.join(" OR ")
        ))
    }
}

fn strip_top_level_schema_combinators(schema: &mut Value) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };

    let mut notes = Vec::new();
    for name in ["oneOf", "anyOf", "allOf"] {
        if let Some(value) = object.remove(name)
            && let Some(note) = describe_schema_combinator(name, &value)
        {
            notes.push(note);
        }
    }

    if notes.is_empty() {
        return;
    }

    let existing = object
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|description| !description.is_empty())
        .map(ToOwned::to_owned);
    let mut description_parts = existing.into_iter().collect::<Vec<_>>();
    description_parts.extend(notes);
    object.insert(
        "description".to_string(),
        Value::String(description_parts.join(" ")),
    );
}

/// Where a key's value holds child schemas. The repair walk and the validation
/// walk both classify keys through this one function, so the set of
/// schema-bearing keys cannot drift between them.
enum ChildSchemas {
    /// A map *of* schemas — the values recurse, the map itself is not a node
    /// (`properties`, `$defs`, `definitions`).
    Map,
    /// The value is itself a schema (`items`, `additionalProperties`).
    Direct,
    /// An array of schemas (`anyOf`, `oneOf`, `allOf`).
    List,
    /// Carries no schema (`type`, `description`, `required`, …).
    None,
}

/// The keyword a tool's display types are under (CONTRACT.md §17).
const X_AOMI: &str = "x-aomi";

/// The path of the first schema node in `schema`, itself (at `path`)
/// included, that carries `x-aomi`; only schema nodes are searched, never
/// property names, examples or defaults. The release check's (display and
/// bundle).
#[cfg(feature = "release")]
pub(crate) fn annotated(schema: &Value, path: &str) -> Option<String> {
    let object = schema.as_object()?;
    if object.contains_key(X_AOMI) {
        return Some(path.to_owned());
    }
    object.iter().find_map(|(key, value)| {
        let at = match path {
            "" => key.clone(),
            path => format!("{path}.{key}"),
        };
        match any_schema_kind(key) {
            ChildSchemas::Map => (value.as_object()?.iter())
                .find_map(|(name, child)| annotated(child, &format!("{at}.{name}"))),
            ChildSchemas::Direct | ChildSchemas::List => match value {
                Value::Array(items) => items.iter().find_map(|child| annotated(child, &at)),
                child => annotated(child, &at),
            },
            ChildSchemas::None => None,
        }
    })
}

/// Removes `x-aomi` from every schema node of `schema`, never from a
/// property name, an example or a default: the host's display types, not
/// the model's.
fn strip_annotations(schema: &mut Value) {
    let Value::Object(object) = schema else {
        return;
    };
    object.remove(X_AOMI);
    for (key, value) in object.iter_mut() {
        match any_schema_kind(key) {
            ChildSchemas::Map => {
                if let Value::Object(map) = value {
                    map.values_mut().for_each(strip_annotations);
                }
            }
            ChildSchemas::Direct | ChildSchemas::List => match value {
                Value::Array(items) => items.iter_mut().for_each(strip_annotations),
                child => strip_annotations(child),
            },
            ChildSchemas::None => {}
        }
    }
}

/// Where a key's value holds schemas, in every JSON Schema position (a
/// `Direct` or `List` value may be either form): what finding and removing
/// `x-aomi` walk. The provider repair and validation keep to
/// [`child_schema_kind`].
fn any_schema_kind(key: &str) -> ChildSchemas {
    match key {
        "patternProperties" | "dependentSchemas" | "dependencies" => ChildSchemas::Map,
        "not"
        | "if"
        | "then"
        | "else"
        | "contains"
        | "propertyNames"
        | "additionalItems"
        | "unevaluatedItems"
        | "unevaluatedProperties"
        | "contentSchema" => ChildSchemas::Direct,
        "prefixItems" => ChildSchemas::List,
        key => child_schema_kind(key),
    }
}

fn child_schema_kind(key: &str) -> ChildSchemas {
    match key {
        "properties" | "$defs" | "definitions" => ChildSchemas::Map,
        "items" | "additionalProperties" => ChildSchemas::Direct,
        "anyOf" | "oneOf" | "allOf" => ChildSchemas::List,
        _ => ChildSchemas::None,
    }
}

/// Does this node declare itself an object? Only such nodes carry the
/// `properties` / `required` obligation below the root.
///
/// A `type` array is the documented spelling of a nullable field
/// (`["object", "null"]`), and the obligation applies to it exactly as it does
/// to the bare string. Missing that spelling let nullable object nodes skip
/// both the repair and the check, and `rig`'s own sanitizer keys off the same
/// bare string — so nothing downstream caught them either.
fn declares_object_type(object: &serde_json::Map<String, Value>) -> bool {
    match object.get("type") {
        Some(Value::String(name)) => name == "object",
        Some(Value::Array(names)) => names.iter().any(|name| name.as_str() == Some("object")),
        _ => false,
    }
}

/// Does this node give the provider something to type-check against? OpenAI
/// rejects the whole request over a subschema that declares no `type` (`"In
/// context=('properties', 'x'), schema must have a 'type' key"`), which is what
/// a Rust `serde_json::Value` field generates. A `$ref` or a composition
/// keyword stands in for the missing `type`; nothing else does. Deliberately
/// strict: a stand-in the provider does not actually honour costs the agent every
/// conversation, while an over-strict rule costs it only the one tool.
fn declares_provider_type(object: &serde_json::Map<String, Value>) -> bool {
    const STAND_INS: [&str; 4] = ["$ref", "anyOf", "oneOf", "allOf"];
    object.contains_key("type") || STAND_INS.iter().any(|key| object.contains_key(*key))
}

/// Bring one object node up to the provider grammar: `properties` present as an
/// object, and `required` listing exactly its keys.
///
/// Only meaning-preserving repairs happen here. A node with no `properties`
/// gains an empty one; a node whose `properties` is present but malformed is
/// left alone for the validator to reject, because guessing would change the
/// tool's contract rather than fix it.
/// Whether the node's combinators only say which of its properties are
/// required (`anyOf: [{required: [a]}, {required: [b]}]`). Strict providers
/// reject such branches, and the tool's own parsing enforces them, so they
/// move into the description like a root's.
fn only_required_combinators(object: &serde_json::Map<String, Value>) -> bool {
    let mut any = false;
    for name in ["oneOf", "anyOf", "allOf"] {
        let Some(branches) = object.get(name) else {
            continue;
        };
        let constraint_only = branches.as_array().is_some_and(|branches| {
            branches.iter().all(|branch| {
                branch.as_object().is_some_and(|branch| {
                    branch
                        .keys()
                        .all(|key| matches!(key.as_str(), "required" | "description" | "title"))
                })
            })
        });
        if !constraint_only {
            return false;
        }
        any = true;
    }
    any
}

fn repair_object_node(object: &mut serde_json::Map<String, Value>) {
    match object.get("properties") {
        // Absent means "declares no properties", so an empty map preserves the
        // author's meaning exactly. This is the somm-agent shape.
        None => {
            object.insert(
                "properties".to_string(),
                Value::Object(serde_json::Map::new()),
            );
        }
        // Present but malformed is different: replacing it with `{}` would
        // advertise a tool that takes no arguments, quietly discarding whatever
        // the author meant to declare. Repair cannot recover that intent, so
        // leave it for `tool_schema_provider_error` to reject and the caller to
        // drop.
        Some(value) if !value.is_object() => return,
        Some(_) => {}
    }
    // OpenAI strict mode requires every property to appear in `required`.
    // Serde still accepts missing optional fields as `None` / default.
    let keys = object
        .get("properties")
        .and_then(Value::as_object)
        .map(|props| props.keys().map(|k| Value::String(k.clone())).collect())
        .unwrap_or_default();
    object.insert("required".to_string(), Value::Array(keys));
}

/// Recursive half of [`normalize_tool_schema`]. `is_root` carries the one rule
/// that differs by position: a root with no `type` is assumed to be an object
/// (providers require the tool parameter schema to be one), while a nested node
/// without `type` is left alone — it may legitimately be a bare `anyOf` branch.
fn repair_schema_nodes(schema: &mut Value, is_root: bool) {
    let Value::Object(object) = schema else {
        return;
    };
    if is_root && !object.contains_key("type") {
        object.insert("type".to_string(), Value::String("object".to_string()));
    }

    // Below the root, a missing `type` is inferred only where the node's own
    // keywords already state it: `properties` means object, `items` means
    // array. This is reading the author's schema, not guessing at it — a node
    // that says neither is left for `tool_schema_provider_error`, since naming
    // a type there would invent a contract the tool never declared.
    if !is_root && !declares_provider_type(object) {
        if object.contains_key("properties") {
            object.insert("type".to_string(), Value::String("object".to_string()));
        } else if object.contains_key("items") {
            object.insert("type".to_string(), Value::String("array".to_string()));
        }
    }

    // A root whose declared `type` is not `object` is unrepairable, not
    // repairable-by-force: rewriting it would silently change the tool's
    // contract. `tool_schema_provider_error` reports it and the caller drops
    // the tool.
    if declares_object_type(object) {
        if !is_root && only_required_combinators(object) {
            strip_top_level_schema_combinators(schema);
            repair_schema_nodes(schema, false);
            return;
        }
        repair_object_node(object);
    }

    for (key, value) in object.iter_mut() {
        match child_schema_kind(key) {
            ChildSchemas::Map => {
                if let Value::Object(map) = value {
                    for child in map.values_mut() {
                        repair_schema_nodes(child, false);
                    }
                }
            }
            ChildSchemas::Direct => repair_schema_nodes(value, false),
            ChildSchemas::List => {
                if let Value::Array(items) = value {
                    for child in items {
                        repair_schema_nodes(child, false);
                    }
                }
            }
            ChildSchemas::None => {}
        }
    }
}

pub fn normalize_tool_schema(mut schema: Value) -> Value {
    // OpenAI Responses rejects top-level `oneOf` / `anyOf` / `allOf` on custom
    // tool input schemas. Keep the hint in the description and rely on the
    // tool's own deserializer/runtime checks for the actual validation.
    strip_annotations(&mut schema);
    strip_top_level_schema_combinators(&mut schema);
    strip_unsupported_provider_schema_keywords(&mut schema, true);
    repair_schema_nodes(&mut schema, true);
    schema
}

/// Why a *normalized* schema is still unusable as a provider tool parameter
/// schema, or `None` when it satisfies the grammar.
///
/// [`normalize_tool_schema`] repairs every violation this reports except the two
/// that cannot be repaired without changing the tool's meaning: a schema that is
/// not a JSON object at all, and a root that declares a `type` other than
/// `object`. Callers drop those tools rather than sending them, because a single
/// invalid tool schema makes the provider reject the *entire* completion request
/// — one malformed tool would otherwise silence the whole conversation.
pub fn tool_schema_provider_error(schema: &Value) -> Option<String> {
    let Value::Object(object) = schema else {
        return Some("tool parameter schema is not a JSON object".to_string());
    };

    match object.get("type") {
        Some(Value::String(name)) if name == "object" => {}
        Some(other) => {
            return Some(format!(
                "tool parameter schema must have type \"object\", found {other}"
            ));
        }
        None => return Some("tool parameter schema has no \"type\"".to_string()),
    }

    check_object_nodes(object, "")
}

/// Why this node's `additionalProperties` is unusable, or `None` when it is
/// something the provider accepts.
///
/// `rig` sets `strict: true` on every function tool it sends and only fills in
/// `additionalProperties` where the schema left it out, so a declared one
/// passes through verbatim. OpenAI's strict mode requires `false` on every
/// object: `true` — what a Rust map field generates — and a subschema are both
/// rejected, and that rejection takes the whole completion request with it.
/// Absent is fine, and is the common case.
///
/// Flipping `true` to `false` would make the tool send, but it would also
/// quietly forbid the open keys the author asked for. Repair stays
/// meaning-preserving; this is reported and the tool is dropped.
fn additional_properties_error(value: &Value, path: &str) -> Option<String> {
    let found = match value {
        Value::Bool(false) => return None,
        Value::Bool(_) => "true",
        Value::Object(_) => "a subschema",
        _ => "a non-schema value",
    };
    Some(format!(
        "`{path}` is {found}, but OpenAI strict mode requires `additionalProperties: false` \
         on every object"
    ))
}

/// Recursive half of [`tool_schema_provider_error`]. `path` names the offending
/// node the way providers do (`In context=('properties','x')`), so the reason
/// text points the agent builder at the exact subschema.
fn check_object_nodes(object: &serde_json::Map<String, Value>, path: &str) -> Option<String> {
    let location = if path.is_empty() {
        "the root schema".to_string()
    } else {
        format!("`{path}`")
    };

    // A subschema with no `type` is the shape that killed world-markets: OpenAI
    // 400s the ENTIRE completion request over it, so every conversation in the
    // agent dies rather than just the tool. The root's own `type` is checked by
    // the caller.
    if !path.is_empty() && !declares_provider_type(object) {
        return Some(format!(
            "{location} declares no `type` (a `serde_json::Value` field generates this); \
             providers reject a subschema without one"
        ));
    }

    if declares_object_type(object) || path.is_empty() {
        let Some(properties) = object.get("properties").and_then(Value::as_object) else {
            return Some(format!(
                "{location} is an object schema with no `properties`"
            ));
        };
        match object.get("required") {
            Some(Value::Array(required)) => {
                let declared: HashSet<&str> = properties.keys().map(String::as_str).collect();
                let listed: HashSet<&str> = required.iter().filter_map(Value::as_str).collect();
                if declared != listed {
                    return Some(format!(
                        "{location} has a `required` list that does not match its `properties`"
                    ));
                }
            }
            Some(_) => return Some(format!("{location} has a non-array `required`")),
            None => return Some(format!("{location} is missing `required`")),
        }
    }

    for (key, value) in object {
        let child_path = |segment: &str| {
            if path.is_empty() {
                segment.to_string()
            } else {
                format!("{path}.{segment}")
            }
        };
        // Every value in a schema position must itself be a schema: a string, a
        // number, an array is malformed and would reach the provider as
        // garbage, so it is reported rather than walked past. JSON Schema also
        // admits a bare boolean as a schema, but the only place the provider
        // tolerates one is `additionalProperties`, which has its own rule
        // below. Anywhere else a bare `true` is JSON Schema's "anything", which
        // is rejected for exactly the reason a typeless object node is.
        let check = |value: &Value, path: String| match value {
            Value::Object(child) => check_object_nodes(child, &path),
            Value::Bool(_) => Some(format!(
                "`{path}` is a bare boolean schema, which declares no `type`"
            )),
            other => Some(format!(
                "`{path}` is in a schema position but is not a schema: {other}"
            )),
        };
        let found = match child_schema_kind(key) {
            ChildSchemas::Map => match value {
                Value::Object(map) => map
                    .iter()
                    .find_map(|(name, child)| check(child, child_path(&format!("{key}.{name}")))),
                other => Some(format!(
                    "`{}` must be an object mapping names to schemas, found {other}",
                    child_path(key)
                )),
            },
            ChildSchemas::Direct if key == "additionalProperties" => {
                additional_properties_error(value, &child_path(key))
            }
            ChildSchemas::Direct => check(value, child_path(key)),
            ChildSchemas::List => match value {
                Value::Array(items) => items.iter().enumerate().find_map(|(index, child)| {
                    check(child, child_path(&format!("{key}[{index}]")))
                }),
                other => Some(format!(
                    "`{}` must be an array of schemas, found {other}",
                    child_path(key)
                )),
            },
            ChildSchemas::None => None,
        };
        if found.is_some() {
            return found;
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_types_leave_schema_nodes_only() {
        let schema = json!({
            "type": "object",
            "x-aomi": { "result": { "type": "object", "properties": {} } },
            "properties": {
                "x-aomi": { "type": "string" },
                "token": { "type": "string", "x-aomi": "token", "examples": [{ "x-aomi": 1 }] }
            }
        });
        #[cfg(feature = "release")]
        assert_eq!(annotated(&schema, ""), Some(String::new()));
        #[cfg(feature = "release")]
        assert_eq!(
            annotated(&schema["properties"]["token"], "token"),
            Some("token".into())
        );
        let provider = normalize_tool_schema(schema);
        assert!(provider["properties"]["x-aomi"].is_object());
        assert!(provider.get("x-aomi").is_none());
        assert!(provider["properties"]["token"].get("x-aomi").is_none());
        assert_eq!(provider["properties"]["token"]["examples"][0]["x-aomi"], 1);
        // Example data is no schema node.
        #[cfg(feature = "release")]
        assert_eq!(
            annotated(
                &json!({ "type": "string", "examples": [{ "x-aomi": 1 }] }),
                ""
            ),
            None
        );
    }

    #[test]
    fn display_types_are_found_and_removed_in_every_schema_position() {
        for (keyword, child) in [
            (
                "patternProperties",
                json!({ "^a": { "type": "string", "x-aomi": "token" } }),
            ),
            ("not", json!({ "type": "string", "x-aomi": "token" })),
            ("if", json!({ "type": "string", "x-aomi": "token" })),
            (
                "prefixItems",
                json!([{ "type": "string", "x-aomi": "token" }]),
            ),
            ("items", json!([{ "type": "string", "x-aomi": "token" }])),
            (
                "dependentSchemas",
                json!({ "a": { "type": "object", "x-aomi": "token" } }),
            ),
            (
                "propertyNames",
                json!({ "type": "string", "x-aomi": "token" }),
            ),
            ("contains", json!({ "type": "string", "x-aomi": "token" })),
        ] {
            let schema = json!({
                "type": "object",
                "properties": { "a": { "type": "array", keyword: child } }
            });
            #[cfg(feature = "release")]
            assert!(
                annotated(&schema, "").is_some_and(|at| at.contains(keyword)),
                "{keyword}"
            );
            let provider = normalize_tool_schema(schema);
            assert!(
                !provider.to_string().contains("x-aomi"),
                "{keyword}: {provider}"
            );
        }
    }

    #[test]
    fn the_wallet_arg_is_added_once_and_never_over_a_tool_s_own() {
        let schema =
            with_wallet_arg(json!({"type": "object", "properties": {"to": {"type": "string"}}}));
        // Nullable, so a strict schema lets the model leave it empty.
        assert_eq!(
            schema["properties"][WALLET_ARG]["type"],
            json!(["string", "null"])
        );
        let own = json!({"type": "object", "properties": {"wallet_id": {"type": "integer"}}});
        assert_eq!(with_wallet_arg(own.clone()), own);
    }

    #[test]
    fn normalize_tool_schema_strips_unique_items_recursively() {
        let schema = normalize_tool_schema(json!({
            "type": "object",
            "properties": {
                "tx_ids": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "integer" }
                        },
                        "required": ["id"],
                        "uniqueItems": true
                    },
                    "uniqueItems": true
                }
            }
        }));

        assert!(schema["properties"]["tx_ids"].get("uniqueItems").is_none());
        assert!(
            schema["properties"]["tx_ids"]["items"]
                .get("uniqueItems")
                .is_none()
        );
    }

    #[test]
    fn normalize_tool_schema_rewrites_one_of_to_any_of() {
        let schema = normalize_tool_schema(json!({
            "type": "object",
            "properties": {
                "data": {
                    "type": "object",
                    "oneOf": [
                        { "type": "object", "required": ["raw"] },
                        { "type": "object", "required": ["encode"] }
                    ]
                }
            }
        }));

        assert!(schema["properties"]["data"].get("oneOf").is_none());
        assert!(schema["properties"]["data"]["anyOf"].is_array());
    }

    #[test]
    fn normalize_tool_schema_removes_top_level_combinators() {
        let schema = normalize_tool_schema(json!({
            "type": "object",
            "properties": {
                "unsigned_tx": { "type": ["string", "null"] },
                "tx_id": { "type": ["integer", "null"] }
            },
            "anyOf": [
                { "required": ["unsigned_tx"] },
                { "required": ["tx_id"] }
            ],
            "oneOf": [
                { "required": ["unsigned_tx"] },
                { "required": ["tx_id"] }
            ],
            "allOf": [
                { "type": "object" }
            ]
        }));

        assert!(schema.get("oneOf").is_none());
        assert!(schema.get("anyOf").is_none());
        assert!(schema.get("allOf").is_none());
        assert!(schema["required"].is_array());
        assert!(
            schema["description"]
                .as_str()
                .expect("description should preserve combinator hint")
                .contains("requires unsigned_tx OR requires tx_id")
        );
    }

    /// Every shape the grammar claims to repair must come out of
    /// `normalize_tool_schema` clean. This is the contract the "one bad tool
    /// can never kill the whole conversation" invariant rests on: anything
    /// left reported here is dropped by the caller instead of being sent.
    #[test]
    fn normalize_tool_schema_repairs_every_supported_shape() {
        let repairable = [
            // A bare `{}` — no `type` at all.
            json!({}),
            // The shape that broke somm-agent's `get_risk_snapshot` in prod:
            // an object schema with no `properties`, which OpenAI rejects with
            // "object schema missing properties" and a 400 on the whole request.
            json!({ "type": "object" }),
            // A nested object node with the same defect.
            json!({
                "type": "object",
                "properties": { "a": { "type": "object" } }
            }),
            // `required` naming a key that `properties` does not declare.
            json!({
                "type": "object",
                "properties": { "a": { "type": "string" } },
                "required": ["a", "ghost"]
            }),
            // Object nodes reached through every schema-bearing position.
            // `additionalProperties` carries `false` here rather than a
            // subschema: strict mode admits only `false`, so a subschema there
            // is unrepairable and belongs with the reported shapes below.
            json!({
                "type": "object",
                "properties": {
                    "list": { "type": "array", "items": { "type": "object" } },
                    "choice": { "anyOf": [{ "type": "object" }, { "type": "string" }] },
                    "extra": { "type": "object", "additionalProperties": false }
                },
                "$defs": { "shared": { "type": "object" } }
            }),
            // A nullable object: `["object", "null"]` carries the same
            // `properties` / `required` obligation as the bare string form.
            json!({
                "type": "object",
                "properties": { "maybe": { "type": ["object", "null"] } }
            }),
        ];

        for schema in repairable {
            let normalized = normalize_tool_schema(schema.clone());
            assert_eq!(
                tool_schema_provider_error(&normalized),
                None,
                "grammar claims to repair {schema} but left it invalid: {normalized}"
            );
        }
    }

    /// A value sitting in a schema position that is not a schema would reach
    /// the provider as garbage. Repair cannot invent the author's intent, so
    /// the tool is reported and dropped.
    #[test]
    fn tool_schema_provider_error_rejects_non_schema_children() {
        let cases = [
            // A property whose value is a bare string, not a subschema.
            json!({ "type": "object", "properties": { "x": "not-a-schema" } }),
            // `properties` itself is not a map of schemas.
            json!({ "type": "object", "properties": ["x"] }),
            // A composition branch that is not a schema.
            json!({ "type": "object", "properties": { "x": { "anyOf": ["nope"] } } }),
            // `items` in a schema position holding a scalar.
            json!({ "type": "object", "properties": { "x": { "type": "array", "items": 3 } } }),
        ];

        for schema in cases {
            let normalized = normalize_tool_schema(schema.clone());
            assert!(
                tool_schema_provider_error(&normalized).is_some(),
                "expected {schema} to be reported, normalized to {normalized}"
            );
        }
    }

    /// Uniswap V4's `pool_key` accepts either spelling of the tick spacing,
    /// said as `anyOf` branches that only list `required`. Strict mode rejects
    /// those branches, and every request that offered the tool failed.
    #[test]
    fn required_only_combinators_below_the_root_move_to_the_description() {
        let normalized = normalize_tool_schema(json!({
            "type": "object",
            "properties": {
                "pool_key": {
                    "type": "object",
                    "properties": {
                        "tick_spacing": { "type": "integer" },
                        "tickSpacing": { "type": "integer" }
                    },
                    "anyOf": [{ "required": ["tick_spacing"] }, { "required": ["tickSpacing"] }]
                }
            }
        }));
        assert_eq!(tool_schema_provider_error(&normalized), None);
        let pool_key = &normalized["properties"]["pool_key"];
        assert!(pool_key.get("anyOf").is_none());
        assert!(
            pool_key["description"]
                .as_str()
                .unwrap()
                .contains("tickSpacing")
        );
    }

    /// JSON Schema admits a bare boolean as a schema, and
    /// `additionalProperties: false` is the common strict-mode idiom — the
    /// non-schema check above must not sweep it up.
    #[test]
    fn tool_schema_provider_error_accepts_boolean_subschemas() {
        let normalized = normalize_tool_schema(json!({
            "type": "object",
            "properties": {
                "x": { "type": "object", "additionalProperties": false }
            }
        }));

        assert_eq!(tool_schema_provider_error(&normalized), None);
    }

    /// The shape that took world-markets (agent 2937607) off the air on
    /// staging: `record_world_correction` declares `Option<serde_json::Value>`
    /// fields, whose subschemas carry no `type`, and OpenAI 400s the whole
    /// completion request — "In context=('properties', 'accepted_intent'),
    /// schema must have a 'type' key" — so every turn in the agent died before
    /// the model emitted a token. Nothing here is repairable without inventing
    /// a contract the tool never declared, so the tool is reported and dropped.
    #[test]
    fn tool_schema_provider_error_rejects_typeless_subschemas() {
        let cases = [
            // `Option<Value>`: the property schema is empty.
            json!({ "type": "object", "properties": { "accepted_intent": {} } }),
            // The same field with a doc comment attached — still no `type`.
            json!({
                "type": "object",
                "properties": { "accepted_intent": { "description": "free-form intent" } }
            }),
            // JSON Schema's bare `true` ("anything"), the other rendering of
            // the same Rust type.
            json!({ "type": "object", "properties": { "accepted_intent": true } }),
            // Typeless nodes reached through the other schema positions.
            json!({ "type": "object", "properties": { "x": { "type": "array", "items": {} } } }),
            json!({
                "type": "object",
                "properties": { "x": { "anyOf": [{ "type": "string" }, {}] } }
            }),
        ];

        for schema in cases {
            let normalized = normalize_tool_schema(schema.clone());
            let reason = tool_schema_provider_error(&normalized);
            assert!(
                reason.is_some(),
                "expected {schema} to be reported, normalized to {normalized}"
            );
        }
    }

    /// A missing `type` is inferred only where the node's own keywords already
    /// state it. These stay usable rather than costing the agent a tool.
    #[test]
    fn normalize_tool_schema_infers_type_from_nested_keywords() {
        let normalized = normalize_tool_schema(json!({
            "type": "object",
            "properties": {
                "nested": { "properties": { "id": { "type": "integer" } } },
                "list": { "items": { "type": "string" } }
            }
        }));

        assert_eq!(normalized["properties"]["nested"]["type"], json!("object"));
        assert_eq!(normalized["properties"]["list"]["type"], json!("array"));
        assert_eq!(tool_schema_provider_error(&normalized), None);
    }

    /// A `$ref` or a composition keyword carries the type in the provider's
    /// eyes, so requiring `type` must not sweep those up.
    #[test]
    fn tool_schema_provider_error_accepts_type_stand_ins() {
        let normalized = normalize_tool_schema(json!({
            "type": "object",
            "properties": {
                "ref": { "$ref": "#/$defs/shared" },
                "choice": { "anyOf": [{ "type": "string" }, { "type": "integer" }] }
            },
            "$defs": { "shared": { "type": "object", "properties": {} } }
        }));

        assert_eq!(tool_schema_provider_error(&normalized), None);
    }

    /// `rig` sets `strict: true` on every function tool and only fills in an
    /// `additionalProperties` the schema omitted, so a declared one reaches
    /// OpenAI verbatim — and strict mode admits only `false`. An open object is
    /// therefore the same class of outage as a typeless one: the provider
    /// rejects the whole request, not the offending tool.
    #[test]
    fn tool_schema_provider_error_rejects_open_objects() {
        let cases = [
            // What a Rust `Map<String, Value>` field generates — the shape
            // `record_world_correction` would still have shipped with.
            json!({
                "type": "object",
                "properties": {
                    "accepted_intent": { "type": ["object", "null"], "additionalProperties": true }
                }
            }),
            // The bare-string spelling of the same thing.
            json!({
                "type": "object",
                "properties": { "bag": { "type": "object", "additionalProperties": true } }
            }),
            // A typed map (`Map<String, String>`): still an open object.
            json!({
                "type": "object",
                "properties": {
                    "bag": { "type": "object", "additionalProperties": { "type": "string" } }
                }
            }),
        ];

        for schema in cases {
            let normalized = normalize_tool_schema(schema.clone());
            let reason = tool_schema_provider_error(&normalized)
                .unwrap_or_else(|| panic!("expected {schema} to be reported, got {normalized}"));
            assert!(
                reason.contains("additionalProperties"),
                "reason should name the offending keyword, got: {reason}"
            );
        }
    }

    /// The two shapes strict mode accepts: `false`, and absent — `rig` fills in
    /// `false` where the schema left it out, so omitting it is the common and
    /// correct case.
    #[test]
    fn tool_schema_provider_error_accepts_closed_and_absent_additional_properties() {
        for value in [Some(json!(false)), None] {
            let mut property =
                json!({ "type": "object", "properties": { "id": { "type": "string" } } });
            if let Some(value) = value.clone() {
                property["additionalProperties"] = value;
            }
            let normalized = normalize_tool_schema(json!({
                "type": "object",
                "properties": { "nested": property }
            }));
            assert_eq!(
                tool_schema_provider_error(&normalized),
                None,
                "additionalProperties = {value:?} should be accepted, got {normalized}"
            );
        }
    }

    /// A nullable object is spelled `["object", "null"]`, and `rig`'s own
    /// sanitizer keys off the bare string — so if the grammar skipped the array
    /// form too, nothing downstream would repair it and the provider would
    /// reject the request for a missing `properties`.
    #[test]
    fn normalize_tool_schema_repairs_nullable_object_nodes() {
        let normalized = normalize_tool_schema(json!({
            "type": "object",
            "properties": { "maybe": { "type": ["object", "null"] } }
        }));

        assert_eq!(normalized["properties"]["maybe"]["properties"], json!({}));
        assert_eq!(normalized["properties"]["maybe"]["required"], json!([]));
        assert_eq!(tool_schema_provider_error(&normalized), None);
    }

    #[test]
    fn tool_schema_provider_error_reports_unrepairable_shapes() {
        // Not a JSON object at all.
        assert!(tool_schema_provider_error(&json!("nope")).is_some());
        // A declared non-object root: rewriting the type would silently change
        // the tool's contract, so this is dropped rather than repaired.
        let normalized = normalize_tool_schema(json!({ "type": "string" }));
        assert!(tool_schema_provider_error(&normalized).is_some());
    }

    #[test]
    fn normalize_tool_schema_names_the_offending_subschema() {
        // Reason text is builder-facing, so it has to point at the node.
        let reason = tool_schema_provider_error(&json!({
            "type": "object",
            "properties": { "inner": { "type": "object" } },
            "required": ["inner"]
        }))
        .expect("unrepaired nested object should be reported");
        assert!(
            reason.contains("properties.inner"),
            "reason should name the offending path, got: {reason}"
        );
    }

    #[test]
    fn normalize_tool_schema_preserves_nested_any_of() {
        let schema = normalize_tool_schema(json!({
            "type": "object",
            "properties": {
                "value": {
                    "anyOf": [
                        { "type": "string" },
                        { "type": "integer" }
                    ]
                }
            }
        }));

        assert!(schema["properties"]["value"]["anyOf"].is_array());
    }
}
