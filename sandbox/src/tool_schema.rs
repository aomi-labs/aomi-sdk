//! How a tool's output schema travels: inside the schema `describe()` reports
//! for its arguments, under [`OUTPUT_SCHEMA_KEY`], so the WIT stays as it is.
//! A host takes it out with [`split_tool_schema`] before it reads the rest as
//! the argument schema.

use serde_json::{Map, Value};

/// The reserved root key of a `describe()` schema that holds the JSON Schema of
/// the tool's output: its `data` value, or the summary of a `stage` or `sign`.
pub const OUTPUT_SCHEMA_KEY: &str = "x-aomi-output";

/// A `describe()` schema as the argument schema and the output schema. The
/// second is `None` for a component built before output schemas.
pub fn split_tool_schema(mut schema: Value) -> (Value, Option<Value>) {
    let output = schema
        .as_object_mut()
        .and_then(|root| root.remove(OUTPUT_SCHEMA_KEY));
    (schema, output)
}

/// Why `schema` says nothing about a tool's output, or `None` when its root
/// states a structure: an object with named or typed members, an array of
/// typed items, a scalar, or a choice among those. Fields inside may be
/// untyped (`serde_json::Value`).
pub fn output_schema_error(schema: &Value) -> Option<String> {
    if !schema.is_object() {
        return Some("the output schema is not a JSON object".into());
    }
    (!states_type(schema, schema, &mut Vec::new())).then(|| {
        "the output schema leaves the whole value untyped (`serde_json::Value`, a map or list of \
         it, or an object with no fields); name the fields the tool returns"
            .into()
    })
}

/// Whether `schema` (in `root`, for its `$ref`s) says what its value is.
/// `open` holds the references being followed: a cycle states nothing.
fn states_type<'a>(schema: &'a Value, root: &'a Value, open: &mut Vec<&'a str>) -> bool {
    let Some(node) = schema.as_object() else {
        return false;
    };
    if node.contains_key("const") || node.contains_key("enum") {
        return true;
    }
    if let Some(reference) = node.get("$ref").and_then(Value::as_str)
        && !open.contains(&reference)
        && let Some(target) = (reference.strip_prefix('#')).and_then(|path| root.pointer(path))
    {
        open.push(reference);
        let states = states_type(target, root, open);
        open.pop();
        if states {
            return true;
        }
    }
    let branches = |key: &str| node.get(key).and_then(Value::as_array);
    for key in ["anyOf", "oneOf"] {
        if let Some(branches) = branches(key)
            && !branches.is_empty()
            && branches.iter().all(|b| states_type(b, root, open))
        {
            return true;
        }
    }
    if let Some(parts) = branches("allOf")
        && parts.iter().any(|part| states_type(part, root, open))
    {
        return true;
    }
    match node.get("type") {
        Some(Value::String(name)) => states_kind(name, node, root, open),
        Some(Value::Array(names)) => {
            !names.is_empty()
                && names.iter().all(|name| {
                    (name.as_str()).is_some_and(|name| states_kind(name, node, root, open))
                })
        }
        _ => false,
    }
}

fn states_kind<'a>(
    name: &str,
    node: &'a Map<String, Value>,
    root: &'a Value,
    open: &mut Vec<&'a str>,
) -> bool {
    let filled = |key: &str| match node.get(key) {
        Some(Value::Object(members)) => !members.is_empty(),
        Some(Value::Array(members)) => !members.is_empty(),
        _ => false,
    };
    match name {
        "object" => {
            filled("properties")
                || filled("patternProperties")
                || node.get("additionalProperties").is_some_and(|rest| {
                    *rest == Value::Bool(false) || states_type(rest, root, open)
                })
        }
        "array" => {
            filled("prefixItems")
                || (node.get("items")).is_some_and(|item| states_type(item, root, open))
        }
        "string" | "number" | "integer" | "boolean" | "null" => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_output_schema_leaves_the_arguments_as_they_were() {
        let arguments = json!({
            "type": "object",
            // An argument may have the reserved name; only the root key is taken.
            "properties": { "x-aomi-output": { "type": "string" } },
        });
        assert_eq!(
            split_tool_schema(arguments.clone()),
            (arguments.clone(), None)
        );
        let mut described = arguments.clone();
        described[OUTPUT_SCHEMA_KEY] = json!({ "type": "string" });
        assert_eq!(
            split_tool_schema(described),
            (arguments, Some(json!({ "type": "string" })))
        );
        assert_eq!(split_tool_schema(json!(true)), (json!(true), None));
    }

    #[test]
    fn an_output_schema_states_a_structure_at_its_root() {
        let any = json!({ "description": "anything" });
        for typed in [
            json!({ "type": "object", "properties": { "raw": true } }),
            json!({ "type": "object", "additionalProperties": { "type": "number" } }),
            json!({ "type": "object", "additionalProperties": false }),
            json!({ "type": "array", "items": { "$ref": "#/$defs/Row" },
                "$defs": { "Row": { "type": "object", "properties": { "id": any } } } }),
            json!({ "type": ["object", "null"], "properties": { "id": { "type": "string" } } }),
            json!({ "type": "object", "oneOf": [
                { "properties": { "a": any }, "type": "object" }, { "const": "none" } ] }),
            json!({ "allOf": [any, { "type": "string" }] }),
            json!({ "type": "null" }),
            json!({ "enum": ["open", "closed"] }),
        ] {
            assert_eq!(output_schema_error(&typed), None, "{typed}");
        }
        for untyped in [
            json!(true),
            json!({}),
            json!({ "title": "AnyValue", "$schema": "https://json-schema.org/draft/2020-12/schema" }),
            json!({ "type": "object" }),
            json!({ "type": "object", "properties": {} }),
            json!({ "type": "object", "additionalProperties": true }),
            json!({ "type": "array", "items": true }),
            json!({ "type": "array" }),
            json!({ "anyOf": [{ "type": "string" }, {}] }),
            json!({ "$ref": "#/$defs/Any", "$defs": { "Any": true } }),
            json!({ "$ref": "#/$defs/Loop", "$defs": { "Loop": { "$ref": "#/$defs/Loop" } } }),
            json!({ "$ref": "https://example.com/reply.json" }),
        ] {
            assert!(output_schema_error(&untyped).is_some(), "{untyped}");
        }
    }
}
