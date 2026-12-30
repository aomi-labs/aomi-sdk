//! The output schema of a generated tool: the operation's success response
//! from the OpenAPI document, as the JSON Schema `Tool::output_schema` returns.

use std::collections::BTreeSet;

use openapiv3::{OpenAPI, Operation, ReferenceOr, Response, StatusCode};
use serde_json::{Map, Value, json};

const COMPONENT: &str = "#/components/schemas/";

/// What a generated tool returns.
#[derive(Debug, Clone)]
pub(crate) struct Output {
    /// JSON Schema (draft 2020-12), with the components it uses in `$defs`.
    pub schema: Value,
    /// The document leaves the reply untyped, so the tool returns it in a
    /// `data` field, which is what `schema` describes.
    pub untyped: bool,
}

impl Output {
    pub fn of(spec: &OpenAPI, op: &Operation) -> Self {
        let Some(reply) = reply(spec, op) else {
            // No content: the client's reply is `()`, JSON `null`.
            return Self {
                schema: json!({ "type": "null" }),
                untyped: false,
            };
        };
        let mut schema = convert(&reply);
        let components = (spec.components.as_ref())
            .and_then(|c| serde_json::to_value(&c.schemas).ok())
            .unwrap_or_default();
        let mut defs = Map::new();
        let mut wanted = BTreeSet::new();
        references(&reply, &mut wanted);
        while let Some(name) = wanted.pop_first() {
            if !defs.contains_key(&name) {
                let component = &components[&name];
                references(component, &mut wanted);
                defs.insert(name, convert(component));
            }
        }
        if !defs.is_empty() {
            schema["$defs"] = defs.into();
        }
        if aomi_sandbox::output_schema_error(&schema).is_none() {
            return Self {
                schema,
                untyped: false,
            };
        }
        Self {
            schema: json!({
                "type": "object",
                "properties": { "data": { "description": "The API's reply, as it sent it." } },
                "required": ["data"],
            }),
            untyped: true,
        }
    }
}

/// The JSON schema of the first success response (`default` when no 2xx is
/// listed), `null` for content without one; `None` when it has no content.
fn reply(spec: &OpenAPI, op: &Operation) -> Option<Value> {
    let success = |code: &StatusCode| match code {
        StatusCode::Code(code) => (200..300).contains(code),
        StatusCode::Range(range) => *range == 2,
    };
    let mut replies: Vec<&ReferenceOr<Response>> = (op.responses.responses.iter())
        .filter(|(code, _)| success(code))
        .map(|(_, reply)| reply)
        .collect();
    if replies.is_empty() {
        replies.extend(&op.responses.default);
    }
    let media = replies.into_iter().find_map(|reply| {
        let reply = match reply {
            ReferenceOr::Item(reply) => reply,
            ReferenceOr::Reference { reference } => {
                let name = reference.strip_prefix("#/components/responses/")?;
                spec.components.as_ref()?.responses.get(name)?.as_item()?
            }
        };
        (reply.content.iter())
            .find(|(kind, _)| kind.starts_with("application/json"))
            .or_else(|| reply.content.first())
            .map(|(_, media)| media)
    })?;
    Some(serde_json::to_value(&media.schema).unwrap_or_default())
}

/// The names of the component schemas `schema` refers to.
fn references(schema: &Value, names: &mut BTreeSet<String>) {
    match schema {
        Value::Object(node) => {
            let name = (node.get("$ref").and_then(Value::as_str))
                .and_then(|reference| reference.strip_prefix(COMPONENT));
            names.extend(name.map(str::to_owned));
            node.values().for_each(|child| references(child, names));
        }
        Value::Array(items) => items.iter().for_each(|child| references(child, names)),
        _ => {}
    }
}

/// An OpenAPI 3.0 schema as JSON Schema: its shape only. Bounds, patterns and
/// examples are left out, and `oneOf` becomes `anyOf`, because the generated
/// types enforce neither.
fn convert(schema: &Value) -> Value {
    let Some(node) = schema.as_object() else {
        // `additionalProperties: true`, or nothing said.
        return match schema {
            Value::Bool(any) => json!(any),
            _ => json!({}),
        };
    };
    if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
        let name = reference.strip_prefix(COMPONENT).unwrap_or(reference);
        return json!({ "$ref": format!("#/$defs/{name}") });
    }
    let mut out = Map::new();
    for (key, value) in node {
        let value = match (key.as_str(), value) {
            ("title" | "description" | "type" | "format", Value::String(text))
                if !text.is_empty() =>
            {
                value.clone()
            }
            ("required" | "enum", Value::Array(items)) if !items.is_empty() => value.clone(),
            ("properties", Value::Object(fields)) => (fields.iter())
                .map(|(name, field)| (name.clone(), convert(field)))
                .collect(),
            ("items" | "additionalProperties", _) => convert(value),
            ("allOf" | "anyOf" | "oneOf", Value::Array(parts)) if !parts.is_empty() => {
                let key = if key == "allOf" { "allOf" } else { "anyOf" };
                out.insert(key.into(), parts.iter().map(convert).collect());
                continue;
            }
            _ => continue,
        };
        out.insert(key.clone(), value);
    }
    match node.get("nullable") {
        Some(Value::Bool(true)) => json!({ "anyOf": [out, { "type": "null" }] }),
        _ => out.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The output of the one operation whose 200 reply has `schema` (YAML).
    fn output(schema: &str) -> Output {
        let spec = format!(
            r##"
openapi: 3.0.3
info: {{ title: t, version: "1" }}
paths:
  /x:
    get:
      operationId: getX
      responses:
        "200": {{ $ref: "#/components/responses/X" }}
components:
  responses:
    X: {{ description: ok, content: {{ application/json: {{ schema: {schema} }} }} }}
  schemas:
    Unused: {{ type: string }}
    Any: {{ type: object, additionalProperties: true }}
    Tree:
      type: object
      required: [id, example]
      properties:
        id: {{ type: integer, format: int64, minimum: 1, example: 7 }}
        example: {{ type: string, pattern: "^(?<a>x)$" }}
        note: {{ type: string, nullable: true }}
        children: {{ type: array, items: {{ $ref: "#/components/schemas/Tree" }} }}
"##
        );
        let spec: OpenAPI = serde_yaml::from_str(&spec).unwrap();
        let op = spec.paths.paths["/x"].as_item().unwrap();
        Output::of(&spec, op.get.as_ref().unwrap())
    }

    #[test]
    fn a_typed_reply_keeps_its_shape_and_the_components_it_uses() {
        let out = output(r##"{ type: array, items: { $ref: "#/components/schemas/Tree" } }"##);
        assert!(!out.untyped);
        assert_eq!(
            out.schema,
            json!({
                "type": "array",
                "items": { "$ref": "#/$defs/Tree" },
                "$defs": { "Tree": {
                    "type": "object",
                    "required": ["id", "example"],
                    "properties": {
                        "id": { "type": "integer", "format": "int64" },
                        "example": { "type": "string" },
                        "note": { "anyOf": [{ "type": "string" }, { "type": "null" }] },
                        "children": { "type": "array", "items": { "$ref": "#/$defs/Tree" } },
                    },
                } },
            })
        );
    }

    #[test]
    fn an_untyped_reply_goes_in_a_data_field() {
        for loose in [
            "{ type: object, additionalProperties: true }",
            "{ type: array, items: {} }",
            r##"{ $ref: "#/components/schemas/Any" }"##,
        ] {
            let out = output(loose);
            assert!(out.untyped, "{loose}");
            assert_eq!(out.schema["required"], json!(["data"]));
            assert_eq!(aomi_sandbox::output_schema_error(&out.schema), None);
        }
    }
}
