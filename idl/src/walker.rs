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
    #[error("type `{0}` goes through more than {RESOLVE_DEPTH} references (a cycle?)")]
    TooManyReferences(String),
    #[error("data nested more than {NESTING_MAX} levels deep")]
    TooDeep,
    #[error("more than {EMPTY_MAX} elements of no width")]
    TooManyElements,
    #[error("malformed IDL type node: {0}")]
    BadTypeNode(String),
    #[error("trailing {bytes} bytes after struct decode — schema mismatch")]
    TrailingBytes { bytes: usize },
}

/// The most references ([`resolve`]) one type goes through.
pub const RESOLVE_DEPTH: usize = 16;

/// The deepest a decoded value nests (structs, options, vecs, arrays,
/// enums): a recursive type and crafted data never exhaust the stack.
const NESTING_MAX: u8 = 64;

/// The most array and vec elements of no width (an empty struct) one
/// value holds: the bytes bound every other element.
const EMPTY_MAX: usize = 65_536;

/// What one decode or encode may still do: the same bounds on both sides,
/// so neither writes what the other refuses.
#[derive(Default)]
pub(crate) struct Budget {
    /// How deep the value being walked nests.
    depth: u8,
    /// The elements of no width read so far.
    empty: usize,
}

impl Budget {
    /// One value deeper: at most [`NESTING_MAX`].
    pub(crate) fn enter(&mut self) -> Result<(), WalkError> {
        if self.depth == NESTING_MAX {
            return Err(WalkError::TooDeep);
        }
        self.depth += 1;
        Ok(())
    }

    pub(crate) fn leave(&mut self) {
        self.depth -= 1;
    }

    /// An array or vec element that took no bytes: at most [`EMPTY_MAX`].
    pub(crate) fn element(&mut self, width: usize) -> Result<(), WalkError> {
        if width == 0 {
            self.empty += 1;
            if self.empty > EMPTY_MAX {
                return Err(WalkError::TooManyElements);
            }
        }
        Ok(())
    }
}

/// Checks that every reference a value of type `node` can reach resolves
/// as [`resolve_present`] reads it (the display's reading too): through
/// structs, enum payloads, options, vecs and arrays, each type once. A
/// recursive struct is a type; a reference chain longer than
/// [`RESOLVE_DEPTH`] (one through options to itself) is not.
pub fn check_type(types: &[Value], node: &Value) -> Result<(), WalkError> {
    let mut seen = std::collections::HashSet::new();
    let mut todo = vec![node];
    while let Some(node) = todo.pop() {
        let node = resolve_present(types, node)?;
        if !seen.insert(std::ptr::from_ref(node)) {
            continue;
        }
        let wrapped = ["coption", "vec"].iter().find_map(|w| node.get(*w));
        if let Some(inner) = wrapped.or_else(|| node.get("array").and_then(|a| a.get(0))) {
            todo.push(inner);
            continue;
        }
        let variants = node.get("variants").and_then(Value::as_array);
        let fields = (node.get("fields").and_then(Value::as_array).into_iter()).chain(
            (variants.into_iter().flatten())
                .filter_map(|v| v.get("fields").and_then(Value::as_array)),
        );
        // A named field is `{ name, type }`; a tuple variant's, the type.
        todo.extend(fields.flatten().map(|f| f.get("type").unwrap_or(f)));
    }
    Ok(())
}

/// Cursor over a `&[u8]` slice. Forward-only; each `take_*` advances.
struct Cursor<'a> {
    buf: &'a [u8],
    offset: usize,
    /// A field whose length the data decides was read.
    sized_by_data: bool,
    budget: Budget,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self {
            buf,
            offset: 0,
            sized_by_data: false,
            budget: Budget::default(),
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
    let type_node = account_type(idl, account_name)?;

    let mut cursor = Cursor::new(body);
    let value = walk(idl, &mut cursor, type_node)?;
    Ok((value, cursor))
}

/// The type account `account_name` decodes as, which
/// [`decode_account_fields`] walks. `accounts[*].type` is the raw `type`
/// JSON. Two shapes are common:
///  1. inline: `{ "kind": "struct", "fields": [...] }`
///  2. forward-ref: the type is empty / { "defined": ... } and the real
///     struct lives in `idl.types[*]`, under the name it gives or the
///     account's own.
pub fn account_type<'a>(idl: &'a Idl, account_name: &str) -> Result<&'a Value, WalkError> {
    let entry = (idl.accounts.iter())
        .find(|a| a.name == account_name)
        .ok_or_else(|| WalkError::UnknownDefined(account_name.to_string()))?;
    let node = effective_type_node(idl, &entry.r#type, account_name);
    resolve(&idl.types, node)
}

/// `node` with each `defined` reference followed through `types` (the
/// entry's `type`, or the entry): the first node that is no reference. The
/// one reading of a reference, which [`decode_account_fields`] and the
/// display both use: a reference `types` does not have, or more than
/// [`RESOLVE_DEPTH`] of them in a row (a cycle), is an error.
pub fn resolve<'a>(types: &'a [Value], node: &'a Value) -> Result<&'a Value, WalkError> {
    follow(types, node, false)
}

/// [`resolve`], looking through each `option` it reaches too: the type of
/// the value when one is present. Options are wrappers, not references:
/// only references count toward [`RESOLVE_DEPTH`], so an optional type that
/// refers to itself is an error and seventeen options around a byte are
/// not.
pub fn resolve_present<'a>(types: &'a [Value], node: &'a Value) -> Result<&'a Value, WalkError> {
    follow(types, node, true)
}

fn follow<'a>(types: &'a [Value], start: &'a Value, options: bool) -> Result<&'a Value, WalkError> {
    let mut node = start;
    let mut references = 0;
    loop {
        node = match (defined_name(node), node.get("option")) {
            (Some(name), _) if references == RESOLVE_DEPTH => {
                let first = defined_name(start).unwrap_or(name);
                return Err(WalkError::TooManyReferences(first.to_owned()));
            }
            (Some(name), _) => {
                references += 1;
                let found = (types.iter())
                    .find(|t| t.get("name").and_then(Value::as_str) == Some(name))
                    .ok_or_else(|| WalkError::UnknownDefined(name.to_string()))?;
                found.get("type").unwrap_or(found)
            }
            (None, Some(inner)) if options => inner,
            _ => return Ok(node),
        };
    }
}

/// Resolve `accounts[*].type` to the structural definition. When the
/// account-level `type` is empty or just a `defined` ref, fall back to
/// `idl.types[*]` whose `name` matches the account.
fn effective_type_node<'a>(idl: &'a Idl, node: &'a Value, account_name: &str) -> &'a Value {
    // If node is already a struct/enum/primitive, use it as-is.
    if node.get("kind").is_some() || node.is_string() {
        return node;
    }
    // `{ defined: "Name" }` or `{ defined: { name: "Name" } }` → resolve.
    if let Some(name) = defined_name(node)
        && let Some(found) = lookup_type(idl, name)
    {
        return found;
    }
    // Empty / unknown shape — try the implicit fallback: a same-named
    // entry in `types[]` with `kind: struct`. Anchor sometimes emits the
    // account entry with the `type` left empty and the real struct in
    // `types[]`.
    if let Some(found) = lookup_type(idl, account_name) {
        return found;
    }
    node
}

fn defined_name(node: &Value) -> Option<&str> {
    let def = node.get("defined")?;
    if let Some(s) = def.as_str() {
        return Some(s);
    }
    def.get("name").and_then(|n| n.as_str())
}

fn lookup_type<'a>(idl: &'a Idl, name: &str) -> Option<&'a Value> {
    idl.types.iter().find_map(|t| {
        let t_name = t.get("name").and_then(|n| n.as_str())?;
        if t_name == name {
            // The actual structural definition lives at `t.type` for
            // modern Anchor; legacy IDLs sometimes flatten it. Try both.
            t.get("type").or(Some(t))
        } else {
            None
        }
    })
}

/// [`walk_node`], at most [`NESTING_MAX`] values deep.
fn walk(idl: &Idl, cur: &mut Cursor<'_>, type_node: &Value) -> Result<Value, WalkError> {
    cur.budget.enter()?;
    let value = walk_node(idl, cur, type_node);
    cur.budget.leave();
    value
}

/// `n` elements of `inner`, each bounded by the bytes it takes or, taking
/// none, by the [`Budget`]: the length (the data's or the IDL's) allocates
/// no more than the bytes left.
fn walk_elements(
    idl: &Idl,
    cur: &mut Cursor<'_>,
    inner: &Value,
    n: usize,
) -> Result<Value, WalkError> {
    let mut out = Vec::with_capacity(n.min(cur.remaining()));
    for _ in 0..n {
        let start = cur.offset;
        out.push(walk(idl, cur, inner)?);
        cur.budget.element(cur.offset - start)?;
    }
    Ok(Value::Array(out))
}

/// The core dispatch — match a `type_node` against the next bytes.
fn walk_node(idl: &Idl, cur: &mut Cursor<'_>, type_node: &Value) -> Result<Value, WalkError> {
    // String primitives: "u8", "bool", "string", "publicKey", ...
    if let Some(prim) = type_node.as_str() {
        return walk_primitive(cur, prim);
    }

    // Container kinds.
    if let Some(kind) = type_node.get("kind").and_then(|k| k.as_str()) {
        return match kind {
            "struct" => walk_struct(idl, cur, type_node),
            "enum" => walk_enum(idl, cur, type_node),
            other => Err(WalkError::Unsupported(format!("kind={other}"))),
        };
    }

    // Composite type wrappers — exactly one key.
    if let Some(inner) = type_node.get("option") {
        return walk_option(idl, cur, inner);
    }
    if let Some(inner) = type_node.get("vec") {
        return walk_vec(idl, cur, inner);
    }
    if let Some(arr) = type_node.get("array") {
        return walk_array(idl, cur, arr);
    }
    if defined_name(type_node).is_some() {
        return walk_node(idl, cur, resolve(&idl.types, type_node)?);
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
            let len = cur.take_u32_le("string len")? as usize;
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

fn walk_struct(idl: &Idl, cur: &mut Cursor<'_>, node: &Value) -> Result<Value, WalkError> {
    let fields = node
        .get("fields")
        .and_then(|f| f.as_array())
        .ok_or_else(|| WalkError::BadTypeNode("struct missing fields[]".to_string()))?;

    let mut out = Map::with_capacity(fields.len());
    for field in fields {
        let name = field
            .get("name")
            .and_then(|n| n.as_str())
            .ok_or_else(|| WalkError::BadTypeNode("struct field missing name".to_string()))?;
        let ty = field
            .get("type")
            .ok_or_else(|| WalkError::BadTypeNode(format!("field `{name}` missing type")))?;
        let value = walk(idl, cur, ty)?;
        out.insert(name.to_string(), value);
    }
    Ok(Value::Object(out))
}

fn walk_enum(idl: &Idl, cur: &mut Cursor<'_>, node: &Value) -> Result<Value, WalkError> {
    let variants = node
        .get("variants")
        .and_then(|v| v.as_array())
        .ok_or_else(|| WalkError::BadTypeNode("enum missing variants[]".to_string()))?;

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

    // Fielded variant: walk the payload as a struct and return
    // `{ variant: "<name>", fields: { ... } }`. C-style variants (no
    // fields) keep the JSON-string shape so simple state enums stay
    // readable.
    if let Some(fields) = variant.get("fields").and_then(|f| f.as_array()) {
        let mut payload = Map::with_capacity(fields.len());
        for field in fields {
            let f_name = field.get("name").and_then(|n| n.as_str()).ok_or_else(|| {
                WalkError::BadTypeNode(format!("enum variant `{name}` field missing name"))
            })?;
            let ty = field.get("type").ok_or_else(|| {
                WalkError::BadTypeNode(format!(
                    "enum variant `{name}` field `{f_name}` missing type"
                ))
            })?;
            payload.insert(f_name.to_string(), walk(idl, cur, ty)?);
        }
        let mut out = Map::with_capacity(2);
        out.insert("variant".to_string(), Value::String(name.to_string()));
        out.insert("fields".to_string(), Value::Object(payload));
        return Ok(Value::Object(out));
    }
    Ok(Value::String(name.to_string()))
}

fn walk_option(idl: &Idl, cur: &mut Cursor<'_>, inner: &Value) -> Result<Value, WalkError> {
    cur.sized_by_data = true;
    let tag = cur.take_u8("Option tag")?;
    match tag {
        0 => Ok(Value::Null),
        1 => walk(idl, cur, inner),
        got => Err(WalkError::BadOptionTag { got }),
    }
}

fn walk_vec(idl: &Idl, cur: &mut Cursor<'_>, inner: &Value) -> Result<Value, WalkError> {
    cur.sized_by_data = true;
    let n = cur.take_u32_le("Vec len")? as usize;
    walk_elements(idl, cur, inner, n)
}

fn walk_array(idl: &Idl, cur: &mut Cursor<'_>, arr: &Value) -> Result<Value, WalkError> {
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
        .ok_or_else(|| WalkError::BadTypeNode("array length not a number".to_string()))?
        as usize;
    walk_elements(idl, cur, inner, n)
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
                    what: "u64",
                    have: 0,
                    ..
                }
            ),
            "{error}"
        );
    }

    /// RV-SDK3 C6: a type referring to itself is an error, never a stack
    /// overflow.
    #[test]
    fn a_reference_to_itself_is_an_error() {
        let idl = idl_with(
            "Loop",
            json!({ "kind": "struct", "fields": [{ "name": "a", "type": { "defined": "A" } }] }),
            json!([{ "name": "A", "type": { "defined": "A" } }]),
        );
        let error = decode_account_fields(&idl, "Loop", &[0; 8]).unwrap_err();
        assert!(
            matches!(error, WalkError::TooManyReferences(ref a) if a == "A"),
            "{error}"
        );
    }

    /// RV-SDK3 C6: a recursive type nests at most `NESTING_MAX` deep,
    /// whatever the data says.
    #[test]
    fn deep_data_is_an_error_not_a_stack_overflow() {
        let idl = idl_with(
            "Node",
            json!({ "kind": "struct", "fields": [{ "name": "next", "type": { "option": { "defined": "Node" } } }] }),
            json!([{ "name": "Node", "type": { "kind": "struct", "fields": [{ "name": "next", "type": { "option": { "defined": "Node" } } }] } }]),
        );
        let mut body = vec![1u8; 200_000];
        body.push(0);
        let error = decode_account_fields(&idl, "Node", &body).unwrap_err();
        assert!(matches!(error, WalkError::TooDeep), "{error}");
        // Shallow data still decodes.
        let value = decode_account_fields(&idl, "Node", &[1, 1, 0]).unwrap();
        assert!(value["next"]["next"]["next"].is_null(), "{value}");
    }

    /// RV-SDK3 C6, RV-SDK4 C3: a fixed array of elements of no width is
    /// bounded apart from the data, never a huge allocation.
    #[test]
    fn an_array_of_empty_elements_is_bounded() {
        let idl = idl_with(
            "Many",
            json!({ "kind": "struct", "fields": [{ "name": "xs", "type": { "array": [{ "defined": "Empty" }, 1_000_000_000_000u64] } }] }),
            json!([{ "name": "Empty", "type": { "kind": "struct", "fields": [] } }]),
        );
        let error = decode_account_fields(&idl, "Many", &[0; 8]).unwrap_err();
        assert!(matches!(error, WalkError::TooManyElements), "{error}");
    }
}
