//! Borsh-from-IDL field walker.
//!
//! Decodes a Borsh byte slice into a `serde_json::Value` driven by an
//! Anchor IDL type node. The IDL's `accounts[*].type` (or a `types[*]`
//! entry referenced via `{ "defined": "Name" }` / `{ "defined": { "name":
//! "Name" } }`) describes the shape; this module walks the bytes against
//! that shape using a single forward cursor.
//!
//! ## Why this lives in `aomi-idl`, not `aomi-tools::svm::decode`
//!
//! Pure schema → JSON. No RPC, no DB, no solana-sdk. Build-time
//! validators (`aomi-guards/build.rs`) and devloop tooling can call the
//! walker without dragging the full tools crate.
//!
//! ## Scope (v1)
//!
//! - Primitives: `bool`, `u8..u128`, `i8..i128`, `string`, `bytes`,
//!   `pubkey` / `publicKey`.
//! - Composites: `{ option: T }`, `{ vec: T }`, `{ array: [T, N] }`,
//!   `{ defined: "Name" }` and the Anchor-0.30 shape
//!   `{ defined: { name: "Name" } }`.
//! - Containers: `{ kind: "struct", fields: [...] }` walked field-by-field
//!   in declaration order. Output is a JSON object keyed by field name.
//!
//! ## Enum encoding
//!
//! - **C-style variant** (no `fields`): decodes to the variant name as
//!   a JSON string, e.g. `"Active"`.
//! - **Fielded variant** (`fields: [{ name, type }, …]`): decodes to
//!   `{ "variant": "Swap", "fields": { "amount": 123, ... } }`. The
//!   payload walks under the same rules as a struct so nested enums /
//!   composites compose recursively.
//!
//! ## Out of scope (v1)
//!
//! - **HashMap / BTreeMap.** Rare in Anchor IDLs; same `Unsupported`
//!   error.
//! - **Token-2022 extension TLV.** Different stream entirely; decoded
//!   separately in the SPL Token decoder (separate deferred backlog).
//!
//! ## Wire format reminder
//!
//! Borsh: little-endian fixed-width ints; `bool` is a single byte;
//! `Option<T>` is a 1-byte tag (0 = None, 1 = Some) followed by `T` iff
//! the tag is 1; `Vec<T>` is `u32 LE` length + N×T; `String` is
//! `u32 LE` length + UTF-8 bytes; `Pubkey` is 32 raw bytes.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::Idl;
use crate::types::{defined_name, lookup_type};

/// Failures while walking. Carry enough context for the agent to know
/// which field tripped without dumping the entire byte stream into the
/// error.
#[derive(Debug, Error)]
pub enum WalkError {
    #[error(
        "unexpected end of buffer while reading {what} (offset={offset}, need={need}, have={have})"
    )]
    EndOfBuffer {
        what: &'static str,
        offset: usize,
        need: usize,
        have: usize,
    },
    #[error("invalid utf-8 in string field: {0}")]
    BadUtf8(#[from] std::string::FromUtf8Error),
    #[error("invalid bool tag {got}, expected 0 or 1")]
    BadBool { got: u8 },
    #[error("invalid Option tag {got}, expected 0 or 1")]
    BadOptionTag { got: u8 },
    #[error("invalid enum variant index {got} (variants={n})")]
    BadEnumIndex { got: u32, n: usize },
    #[error("unsupported IDL type construct: {0}")]
    Unsupported(String),
    #[error("type `{0}` referenced via `defined` not found in IDL types[]")]
    UnknownDefined(String),
    #[error("malformed IDL type node: {0}")]
    BadTypeNode(String),
    #[error("trailing {bytes} bytes after struct decode — schema mismatch")]
    TrailingBytes { bytes: usize },
}

/// Cursor over a `&[u8]` slice. Forward-only; each `take_*` advances.
struct Cursor<'a> {
    buf: &'a [u8],
    offset: usize,
    /// A field whose length the data decides was read.
    sized_by_data: bool,
    depth: usize,
    native: bool,
    nodes_left: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self {
            buf,
            offset: 0,
            sized_by_data: false,
            depth: 0,
            native: false,
            nodes_left: 65_536usize.saturating_add(buf.len().min(1 << 20)),
        }
    }

    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.offset)
    }

    fn take(&mut self, n: usize, what: &'static str) -> Result<&'a [u8], WalkError> {
        if self.remaining() < n {
            return Err(WalkError::EndOfBuffer {
                what,
                offset: self.offset,
                need: n,
                have: self.remaining(),
            });
        }
        let slice = &self.buf[self.offset..self.offset + n];
        self.offset += n;
        Ok(slice)
    }

    fn take_u8(&mut self, what: &'static str) -> Result<u8, WalkError> {
        Ok(self.take(1, what)?[0])
    }

    fn take_u32_le(&mut self, what: &'static str) -> Result<u32, WalkError> {
        let bytes = self.take(4, what)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
}

/// Decode `data` as the named account type from `idl`. The 8-byte
/// discriminator is **not** consumed here — pass `&data[8..]`.
///
/// Returns a JSON object (struct) or a primitive/array/string for
/// top-level non-struct types. Trailing bytes after a top-level struct
/// surface as `WalkError::TrailingBytes`; trailing bytes after a
/// `Vec<u8>` / `string` etc. (which carry their own length prefix) are
/// fine because the cursor stops where Borsh says to.
pub fn decode_account_fields(
    idl: &Idl,
    account_name: &str,
    body: &[u8],
) -> Result<Value, WalkError> {
    let (value, cursor) = walk_account(idl, account_name, body)?;
    match cursor.remaining() {
        0 => Ok(value),
        bytes => Err(WalkError::TrailingBytes { bytes }),
    }
}

/// [`decode_account_fields`] of an account's stored data. An account with a
/// `Vec`, `string`, `bytes` or `Option` keeps its allocated space when the
/// value shrinks, with old bytes after it, which Anchor ignores. A fixed
/// layout fills its space, so there the rest is still a schema mismatch.
pub fn decode_stored_account(
    idl: &Idl,
    account_name: &str,
    body: &[u8],
) -> Result<Value, WalkError> {
    let (value, cursor) = walk_account(idl, account_name, body)?;
    match cursor.remaining() {
        bytes if bytes > 0 && !cursor.sized_by_data => Err(WalkError::TrailingBytes { bytes }),
        _ => Ok(value),
    }
}

fn walk_account<'a>(
    idl: &Idl,
    account_name: &str,
    body: &'a [u8],
) -> Result<(Value, Cursor<'a>), WalkError> {
    let entry = idl
        .accounts
        .iter()
        .find(|a| a.name == account_name)
        .ok_or_else(|| WalkError::UnknownDefined(account_name.to_string()))?;

    // `entry.r#type` is the raw `type` JSON. Two shapes are common:
    //  1. inline: `{ "kind": "struct", "fields": [...] }`
    //  2. forward-ref: the type is empty / { "defined": ... } and the
    //     real struct lives in `idl.types[*]` under the same name.
    let type_node = effective_type_node(&idl.types, &entry.r#type, account_name);

    let mut cursor = Cursor::new(body);
    let value = walk(&idl.types, &mut cursor, type_node)?;
    Ok((value, cursor))
}

/// Only an omitted layout can use the implicit same-name definition.
/// Explicit references are resolved by the normal walker, including errors.
fn effective_type_node<'a>(types: &'a [Value], node: &'a Value, account_name: &str) -> &'a Value {
    if node.is_null() || node.as_object().is_some_and(|obj| obj.is_empty()) {
        lookup_type(types, account_name).unwrap_or(node)
    } else {
        node
    }
}

/// The core dispatch — match a `type_node` against the next bytes.
fn walk(types: &[Value], cur: &mut Cursor<'_>, type_node: &Value) -> Result<Value, WalkError> {
    // A recursive defined type may refer to itself without consuming bytes.
    if cur.depth >= 64 {
        return Err(WalkError::Unsupported("IDL nesting exceeds 64".into()));
    }
    if cur.nodes_left == 0 {
        return Err(WalkError::Unsupported("IDL expansion limit".into()));
    }
    cur.nodes_left -= 1;
    cur.depth += 1;
    let result = walk_node(types, cur, type_node);
    cur.depth -= 1;
    result
}

fn walk_node(types: &[Value], cur: &mut Cursor<'_>, type_node: &Value) -> Result<Value, WalkError> {
    if !crate::types::supported_layout(type_node) {
        return Err(WalkError::Unsupported("serialization".into()));
    }
    // String primitives: "u8", "bool", "string", "publicKey", ...
    if let Some(prim) = type_node.as_str() {
        return walk_primitive(cur, prim);
    }

    // Container kinds.
    if let Some(kind) = type_node.get("kind").and_then(|k| k.as_str()) {
        return match kind {
            "struct" => walk_struct(types, cur, type_node),
            "enum" => walk_enum(types, cur, type_node),
            other => Err(WalkError::Unsupported(format!("kind={other}"))),
        };
    }

    // Composite type wrappers — exactly one key.
    if let Some(inner) = type_node.get("option") {
        return walk_option(types, cur, inner);
    }
    if let Some(inner) = type_node.get("vec") {
        return walk_vec(types, cur, inner);
    }
    if let Some(arr) = type_node.get("array") {
        return walk_array(types, cur, arr);
    }
    if let Some(name) = defined_name(type_node) {
        let resolved =
            lookup_type(types, name).ok_or_else(|| WalkError::UnknownDefined(name.to_string()))?;
        return walk(types, cur, resolved);
    }

    Err(WalkError::BadTypeNode(type_node.to_string()))
}

fn walk_primitive(cur: &mut Cursor<'_>, prim: &str) -> Result<Value, WalkError> {
    match prim {
        "bool" => {
            let b = cur.take_u8("bool")?;
            match b {
                0 => Ok(Value::Bool(false)),
                1 => Ok(Value::Bool(true)),
                got => Err(WalkError::BadBool { got }),
            }
        }
        "u8" => Ok(Value::from(cur.take_u8("u8")? as u64)),
        "u16" => {
            let b = cur.take(2, "u16")?;
            Ok(Value::from(u16::from_le_bytes([b[0], b[1]]) as u64))
        }
        "u32" => Ok(Value::from(cur.take_u32_le("u32")? as u64)),
        "u64" => {
            let b = cur.take(8, "u64")?;
            let v = u64::from_le_bytes(b.try_into().unwrap());
            Ok(Value::from(v))
        }
        "u128" => {
            let b = cur.take(16, "u128")?;
            let v = u128::from_le_bytes(b.try_into().unwrap());
            // JSON can't hold u128 → decimal string. Agent gets a stable
            // textual form it can compare or pass through.
            Ok(Value::String(v.to_string()))
        }
        "i8" => Ok(Value::from(cur.take_u8("i8")? as i8 as i64)),
        "i16" => {
            let b = cur.take(2, "i16")?;
            Ok(Value::from(i16::from_le_bytes([b[0], b[1]]) as i64))
        }
        "i32" => {
            let b = cur.take(4, "i32")?;
            Ok(Value::from(
                i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64
            ))
        }
        "i64" => {
            let b = cur.take(8, "i64")?;
            Ok(Value::from(i64::from_le_bytes(b.try_into().unwrap())))
        }
        "i128" => {
            let b = cur.take(16, "i128")?;
            Ok(Value::String(
                i128::from_le_bytes(b.try_into().unwrap()).to_string(),
            ))
        }
        "string" => {
            cur.sized_by_data = true;
            let len = if cur.native {
                let bytes = cur.take(8, "native string len")?;
                usize::try_from(u64::from_le_bytes(bytes.try_into().unwrap()))
                    .map_err(|_| WalkError::BadTypeNode("native string length overflow".into()))?
            } else {
                cur.take_u32_le("string len")? as usize
            };
            let bytes = cur.take(len, "string body")?;
            Ok(Value::String(String::from_utf8(bytes.to_vec())?))
        }
        "bytes" => {
            cur.sized_by_data = true;
            let len = cur.take_u32_le("bytes len")? as usize;
            let body = cur.take(len, "bytes body")?;
            Ok(Value::String(STANDARD.encode(body)))
        }
        "pubkey" | "publicKey" => {
            let raw = cur.take(32, "pubkey")?;
            Ok(Value::String(bs58::encode(raw).into_string()))
        }
        // f32 / f64 deferred — Anchor IDLs almost never use them and the
        // JSON number space is lossy for f64 NaN/Inf. Add when needed.
        other => Err(WalkError::Unsupported(format!("primitive={other}"))),
    }
}

fn walk_struct(types: &[Value], cur: &mut Cursor<'_>, node: &Value) -> Result<Value, WalkError> {
    let fields = node
        .get("fields")
        .and_then(|f| f.as_array())
        .ok_or_else(|| WalkError::BadTypeNode("struct missing fields[]".to_string()))?;

    walk_fields(types, cur, fields)
}

/// Decode declared instruction/event fields and return any unconsumed tail bytes.
pub(crate) fn decode_args<'a>(
    types: &[Value],
    native: bool,
    args: &[Value],
    body: &'a [u8],
) -> Result<(Value, &'a [u8]), WalkError> {
    crate::schema::validate_fields(types, native, args)
        .map_err(|e| WalkError::BadTypeNode(e.to_string()))?;
    let mut cur = Cursor::new(body);
    cur.native = native;
    let value = walk_fields(types, &mut cur, args)?;
    Ok((value, &body[cur.offset..]))
}

fn walk_fields(
    types: &[Value],
    cur: &mut Cursor<'_>,
    fields: &[Value],
) -> Result<Value, WalkError> {
    let mut out = Map::with_capacity(fields.len());
    for field in fields {
        let name = field
            .get("name")
            .and_then(|n| n.as_str())
            .ok_or_else(|| WalkError::BadTypeNode("struct field missing name".to_string()))?;
        let ty = field
            .get("type")
            .ok_or_else(|| WalkError::BadTypeNode(format!("field `{name}` missing type")))?;
        let value = walk(types, cur, ty)?;
        if out.insert(name.to_string(), value).is_some() {
            return Err(WalkError::BadTypeNode(format!("duplicate field {name}")));
        }
    }
    Ok(Value::Object(out))
}

fn variant_width(variant: &Value) -> Option<usize> {
    let Some(fields) = variant.get("fields") else {
        return Some(0);
    };
    fields.as_array()?.iter().try_fold(0usize, |n, f| {
        n.checked_add(match f.get("type").unwrap_or(f).as_str()? {
            "bool" | "u8" | "i8" => 1,
            "u16" | "i16" => 2,
            "u32" | "i32" => 4,
            "u64" | "i64" => 8,
            "u128" | "i128" => 16,
            "publicKey" | "pubkey" => 32,
            _ => return None,
        })
    })
}

fn walk_enum(types: &[Value], cur: &mut Cursor<'_>, node: &Value) -> Result<Value, WalkError> {
    let variants = node
        .get("variants")
        .and_then(|v| v.as_array())
        .ok_or_else(|| WalkError::BadTypeNode("enum missing variants[]".to_string()))?;

    if variants.len() > 256 {
        return Err(WalkError::Unsupported("enum exceeds one-byte tag".into()));
    }
    // A fielded enum is not necessarily variable-sized. Only infer slack
    // when two variants have provably different widths. Dynamic values
    // actually visited by the walker set sized_by_data themselves.
    let mut widths = variants.iter().filter_map(variant_width);
    if let Some(first) = widths.next() {
        cur.sized_by_data |= widths.any(|w| w != first);
    }
    // Borsh enum discriminator is a single byte for ≤256 variants.
    // Anchor enums up to that size — defensive: error rather than guess.
    let idx = cur.take_u8("enum tag")? as u32;
    let variant = variants.get(idx as usize).ok_or(WalkError::BadEnumIndex {
        got: idx,
        n: variants.len(),
    })?;
    let name = variant
        .get("name")
        .and_then(|n| n.as_str())
        .ok_or_else(|| WalkError::BadTypeNode("enum variant missing name".to_string()))?;

    if let Some(fields) = variant.get("fields").and_then(|f| f.as_array()) {
        let payload = if crate::types::tuple_fields(fields) {
            Value::Array(
                fields
                    .iter()
                    .map(|ty| walk(types, cur, ty))
                    .collect::<Result<_, _>>()?,
            )
        } else {
            walk_fields(types, cur, fields)?
        };
        return Ok(serde_json::json!({"variant": name, "fields": payload}));
    }
    Ok(Value::String(name.to_string()))
}

fn walk_option(types: &[Value], cur: &mut Cursor<'_>, inner: &Value) -> Result<Value, WalkError> {
    cur.sized_by_data = true;
    let tag = cur.take_u8("Option tag")?;
    match tag {
        0 => Ok(Value::Null),
        1 => {
            let value = walk(types, cur, inner)?;
            // JSON null already represents the outer None. Never silently lose a tag.
            if value.is_null() {
                return Err(WalkError::Unsupported(
                    "Some(None) cannot be represented as JSON".into(),
                ));
            }
            Ok(value)
        }
        got => Err(WalkError::BadOptionTag { got }),
    }
}

fn walk_vec(types: &[Value], cur: &mut Cursor<'_>, inner: &Value) -> Result<Value, WalkError> {
    cur.sized_by_data = true;
    let n = cur.take_u32_le("Vec len")? as usize;
    walk_items(types, cur, inner, n, "Vec items")
}

fn walk_array(types: &[Value], cur: &mut Cursor<'_>, arr: &Value) -> Result<Value, WalkError> {
    // Anchor IDL form: `{ "array": [<inner_type>, <N>] }`
    let pair = arr
        .as_array()
        .ok_or_else(|| WalkError::BadTypeNode("array node not a JSON array".to_string()))?;
    if pair.len() != 2 {
        return Err(WalkError::BadTypeNode(format!(
            "array node has {} entries, expected 2",
            pair.len()
        )));
    }
    let inner = &pair[0];
    let n = pair[1]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| WalkError::BadTypeNode("invalid array length".into()))?;
    walk_items(types, cur, inner, n, "array items")
}

fn walk_items(
    types: &[Value],
    cur: &mut Cursor<'_>,
    inner: &Value,
    n: usize,
    what: &'static str,
) -> Result<Value, WalkError> {
    // Empty structs consume no bytes. Bound expansion by nodes, and only
    // reserve space for elements supported by the remaining input.
    if inner.is_string() && n > cur.remaining() {
        return Err(WalkError::EndOfBuffer {
            what,
            offset: cur.offset,
            need: n,
            have: cur.remaining(),
        });
    }
    if n > cur.nodes_left {
        return Err(WalkError::Unsupported("IDL expansion limit".into()));
    }
    let mut out = Vec::with_capacity(n.min(cur.remaining()).min(256));
    for _ in 0..n {
        out.push(walk(types, cur, inner)?);
    }
    Ok(Value::Array(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Build an `Idl` with a single account whose `type` is the given
    /// `accounts[0].type` node and an optional `types[]` array for
    /// `defined` lookups.
    fn idl_with(account_name: &str, account_type: Value, types: Value) -> Idl {
        let raw = json!({
            "name": "test",
            "version": "0.1.0",
            "framework": "anchor",
            "instructions": [],
            "accounts": [
                {
                    "name": account_name,
                    "discriminator": [1, 2, 3, 4, 5, 6, 7, 8],
                    "type": account_type,
                }
            ],
            "types": types,
        });
        Idl::from_value(raw).expect("idl parses")
    }

    #[test]
    fn walks_struct_of_primitives() {
        let idl = idl_with(
            "Account",
            json!({
                "kind": "struct",
                "fields": [
                    { "name": "amount",  "type": "u64" },
                    { "name": "active",  "type": "bool" },
                    { "name": "name",    "type": "string" },
                ]
            }),
            json!([]),
        );

        let mut body = Vec::new();
        body.extend_from_slice(&1_000_000u64.to_le_bytes()); // amount
        body.push(1); // active
        body.extend_from_slice(&3u32.to_le_bytes()); // string len
        body.extend_from_slice(b"abc"); // string body

        let value = decode_account_fields(&idl, "Account", &body).unwrap();
        assert_eq!(value["amount"], 1_000_000);
        assert_eq!(value["active"], true);
        assert_eq!(value["name"], "abc");
    }

    #[test]
    fn walks_pubkey_and_array() {
        let idl = idl_with(
            "Authority",
            json!({
                "kind": "struct",
                "fields": [
                    { "name": "key",  "type": "pubkey" },
                    { "name": "seed", "type": { "array": ["u8", 4] } }
                ]
            }),
            json!([]),
        );

        let mut body = vec![0x11u8; 32];
        body.extend_from_slice(&[0xa, 0xb, 0xc, 0xd]);

        let value = decode_account_fields(&idl, "Authority", &body).unwrap();
        // 32 0x11 bytes → fixed base58 string; assert by re-encoding.
        assert_eq!(value["key"], bs58::encode([0x11u8; 32]).into_string());
        assert_eq!(value["seed"], json!([10, 11, 12, 13]));
    }

    #[test]
    fn walks_option_some_and_none() {
        let idl = idl_with(
            "Maybe",
            json!({
                "kind": "struct",
                "fields": [
                    { "name": "delegate", "type": { "option": "pubkey" } },
                    { "name": "tick",     "type": { "option": "u32" } }
                ]
            }),
            json!([]),
        );

        // delegate = Some([0x22; 32]); tick = None
        let mut body = vec![1u8];
        body.extend_from_slice(&[0x22u8; 32]);
        body.push(0);

        let value = decode_account_fields(&idl, "Maybe", &body).unwrap();
        assert_eq!(value["delegate"], bs58::encode([0x22u8; 32]).into_string());
        assert!(value["tick"].is_null());
    }

    #[test]
    fn walks_vec_of_u64() {
        let idl = idl_with(
            "Tape",
            json!({
                "kind": "struct",
                "fields": [
                    { "name": "values", "type": { "vec": "u64" } }
                ]
            }),
            json!([]),
        );

        let mut body = Vec::new();
        body.extend_from_slice(&3u32.to_le_bytes()); // length
        for v in [10u64, 20, 30] {
            body.extend_from_slice(&v.to_le_bytes());
        }

        let value = decode_account_fields(&idl, "Tape", &body).unwrap();
        assert_eq!(value["values"], json!([10, 20, 30]));
    }

    #[test]
    fn resolves_defined_into_types_table() {
        // Anchor <0.30 uses a bare `{ defined: "Inner" }`; Anchor >=0.30 uses
        // `{ defined: { name: "Inner" } }`. Both shapes must parse identically.
        for (defined, x) in [(json!("Inner"), 42u32), (json!({ "name": "Inner" }), 7)] {
            let idl = idl_with(
                "Outer",
                json!({
                    "kind": "struct",
                    "fields": [
                        { "name": "inner", "type": { "defined": defined } }
                    ]
                }),
                json!([
                    {
                        "name": "Inner",
                        "type": {
                            "kind": "struct",
                            "fields": [
                                { "name": "x", "type": "u32" }
                            ]
                        }
                    }
                ]),
            );

            let value = decode_account_fields(&idl, "Outer", &x.to_le_bytes()).unwrap();
            assert_eq!(value, json!({ "inner": { "x": x } }), "{defined}");
        }
    }

    #[test]
    fn walks_c_style_enum() {
        let idl = idl_with(
            "Holder",
            json!({
                "kind": "struct",
                "fields": [
                    { "name": "state", "type": { "defined": "State" } }
                ]
            }),
            json!([
                {
                    "name": "State",
                    "type": {
                        "kind": "enum",
                        "variants": [
                            { "name": "Idle" },
                            { "name": "Active" },
                            { "name": "Frozen" }
                        ]
                    }
                }
            ]),
        );

        let value = decode_account_fields(&idl, "Holder", &[1u8]).unwrap();
        assert_eq!(value["state"], "Active");
    }

    #[test]
    fn rejects_short_buffer() {
        let idl = idl_with(
            "Account",
            json!({ "kind": "struct", "fields": [{ "name": "v", "type": "u64" }] }),
            json!([]),
        );
        let err = decode_account_fields(&idl, "Account", &[0u8; 3]).unwrap_err();
        match err {
            WalkError::EndOfBuffer { what, .. } => assert_eq!(what, "u64"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn rejects_trailing_bytes_after_struct() {
        let idl = idl_with(
            "Tiny",
            json!({ "kind": "struct", "fields": [{ "name": "v", "type": "u8" }] }),
            json!([]),
        );
        let err = decode_account_fields(&idl, "Tiny", &[1, 2, 3]).unwrap_err();
        assert!(matches!(err, WalkError::TrailingBytes { bytes: 2 }));
        let err = decode_stored_account(&idl, "Tiny", &[1, 2, 3]).unwrap_err();
        assert!(matches!(err, WalkError::TrailingBytes { bytes: 2 }));
    }

    /// Jupiter Lend's `LendingAdmin`: its auths shrank from two to one, so
    /// the old second key and bump follow the value.
    #[test]
    fn a_stored_account_keeps_old_bytes_after_a_shrunk_vec() {
        let idl = idl_with(
            "LendingAdmin",
            json!({ "kind": "struct", "fields": [
                { "name": "next_lending_id", "type": "u16" },
                { "name": "auths", "type": { "vec": "pubkey" } },
                { "name": "bump", "type": "u8" },
            ]}),
            json!([]),
        );
        let mut body = vec![11, 0, 1, 0, 0, 0];
        body.extend([7; 32]);
        body.push(252);
        body.extend([0xd8; 31]);
        body.extend([252, 0, 0]);
        let value = decode_stored_account(&idl, "LendingAdmin", &body).unwrap();
        assert_eq!(value["next_lending_id"], 11);
        assert_eq!(value["auths"].as_array().unwrap().len(), 1);
        assert_eq!(value["bump"], 252);
        // Instruction arguments stay exact.
        assert!(decode_account_fields(&idl, "LendingAdmin", &body).is_err());
    }

    #[test]
    fn walks_enum_with_mixed_c_style_and_fielded_variants() {
        // Holder.state is an enum with both C-style and fielded variants.
        let idl = idl_with(
            "Holder",
            json!({
                "kind": "struct",
                "fields": [
                    { "name": "state", "type": { "defined": "State" } }
                ]
            }),
            json!([
                {
                    "name": "State",
                    "type": {
                        "kind": "enum",
                        "variants": [
                            { "name": "Plain" },
                            {
                                "name": "WithPayload",
                                "fields": [
                                    { "name": "x", "type": "u32" },
                                    { "name": "y", "type": "bool" }
                                ]
                            }
                        ]
                    }
                }
            ]),
        );

        // Tag = 1 → `WithPayload { x: 42, y: true }`.
        let mut body = vec![1u8];
        body.extend_from_slice(&42u32.to_le_bytes());
        body.push(1);
        let value = decode_account_fields(&idl, "Holder", &body).unwrap();
        assert_eq!(
            value["state"],
            json!({ "variant": "WithPayload", "fields": { "x": 42, "y": true } })
        );

        // Tag = 0 → the C-style `Plain` sibling still decodes as a bare string.
        let value = decode_account_fields(&idl, "Holder", &[0u8]).unwrap();
        assert_eq!(value["state"], "Plain");
        assert_eq!(
            decode_stored_account(&idl, "Holder", &[0, 7]).unwrap(),
            value
        );
        assert!(decode_account_fields(&idl, "Holder", &[0, 7]).is_err());
    }

    #[test]
    fn u128_serializes_as_decimal_string() {
        let idl = idl_with(
            "Big",
            json!({ "kind": "struct", "fields": [{ "name": "v", "type": "u128" }] }),
            json!([]),
        );
        let mut body = Vec::new();
        body.extend_from_slice(&(u128::from(u64::MAX) + 1).to_le_bytes());
        let value = decode_account_fields(&idl, "Big", &body).unwrap();
        assert_eq!(value["v"], (u128::from(u64::MAX) + 1).to_string());
    }

    #[test]
    fn zero_sized_elements_are_bounded_even_in_stored_accounts() {
        let empty = json!({"kind":"struct","fields":[]});
        for n in [1, 65536] {
            let idl = idl_with(
                "List",
                json!({"kind":"struct","fields":[{"name":"v","type":{"array":[empty,n]}}]}),
                json!([]),
            );
            let out = decode_stored_account(&idl, "List", &[]);
            if n == 1 {
                assert_eq!(out.unwrap(), json!({"v":[{}]}));
            } else {
                assert!(out.is_err());
            }
        }
    }

    #[test]
    fn a_vec_longer_than_its_bytes_allocates_nothing() {
        let idl = idl_with(
            "List",
            json!({ "kind": "struct", "fields": [{ "name": "v", "type": { "vec": "u64" } }] }),
            json!([]),
        );
        let mut body = u32::MAX.to_le_bytes().to_vec();
        body.extend_from_slice(&7u64.to_le_bytes());
        let error = decode_account_fields(&idl, "List", &body).unwrap_err();
        assert!(
            matches!(
                error,
                WalkError::EndOfBuffer {
                    what: "Vec items",
                    have: 8,
                    ..
                }
            ),
            "{error}"
        );
    }
    #[test]
    fn duplicate_account_fields_cannot_overwrite_values() {
        let idl = idl_with(
            "A",
            json!({"kind":"struct","fields":[
                {"name":"x","type":"u8"},{"name":"x","type":"u8"}
            ]}),
            json!([]),
        );
        assert!(decode_stored_account(&idl, "A", &[1, 2]).is_err());
    }

    #[test]
    fn stored_accounts_reject_fixed_enum_slack_and_unsupported_references() {
        let idl = idl_with(
            "A",
            json!({"kind":"enum","variants":[
                {"name":"X","fields":["u8"]},{"name":"Y","fields":[{"name":"y","type":"u8"}]}
            ]}),
            json!([]),
        );
        assert!(decode_stored_account(&idl, "A", &[0, 7]).is_ok());
        assert!(matches!(
            decode_stored_account(&idl, "A", &[0, 7, 9]),
            Err(WalkError::TrailingBytes { bytes: 1 })
        ));
        let idl = idl_with(
            "A",
            json!({"defined":"B"}),
            json!([
                {"name":"A","type":"u8"}, {"name":"B","serialization":"bytemuck","type":"u8"}
            ]),
        );
        assert!(decode_stored_account(&idl, "A", &[7]).is_err());
    }
}
