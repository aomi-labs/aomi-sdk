//! Borsh-to-IDL encoder — the inverse of [`crate::walker`].
//!
//! Given an Anchor IDL type node and a `serde_json::Value` in the **same
//! shape the walker decodes to**, serialize Borsh bytes. Together with the
//! 8-byte discriminator this produces callable instruction data for **any**
//! registered Anchor program — the SVM analog of EVM ABI encoding
//! (backlog #10, "IDL-based stage encoder"). Until now the agent could only
//! hand-serialize raw base64 instruction data or use a hardcoded protocol
//! skill; this lets it construct arbitrary Anchor calls semantically.
//!
//! ## Value conventions (mirror the walker so encode∘decode is identity)
//!
//! - Integers ≤ 64 bits: JSON number. `u128` / `i128`: decimal **string**
//!   (a JSON number is also accepted when it fits — the walker emits strings
//!   because JSON can't hold 128 bits).
//! - `bool`: JSON bool. `string`: JSON string.
//! - `pubkey` / `publicKey`: base58 string (32 bytes). `bytes`: base64 string.
//! - `{ option: T }`: JSON `null` → absent; any other value → present.
//! - `{ vec: T }`: JSON array (length-prefixed). `{ array: [T, N] }`: JSON
//!   array of exactly `N` (no length prefix).
//! - `{ kind: struct, fields }`: JSON object keyed by field name.
//! - `{ kind: enum, variants }`: `"Variant"` (C-style) or
//!   `{ "variant": "Name", "fields": { ... } }` (fielded).
//! - `{ defined: "Name" }` / `{ defined: { name } }`: resolved via `types[]`.
//!
//! ## Scope (v1) — matches the walker
//!
//! Primitives, option/vec/array, struct, enum, defined refs. `f32`/`f64`
//! and map types are deferred (same as the walker), surfacing `Unsupported`.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use thiserror::Error;

use crate::Idl;
use crate::walker::{Budget, WalkError};

/// Failures while encoding. Each carries the field path so the agent can
/// fix the offending arg without guessing.
#[derive(Debug, Error)]
pub enum EncodeError {
    #[error("instruction `{0}` not found in IDL")]
    UnknownInstruction(String),
    #[error("field `{field}`: expected {expected}")]
    TypeMismatch { field: String, expected: String },
    #[error("field `{0}` missing from args")]
    MissingField(String),
    #[error("field `{field}`: value {value} out of range for {ty}")]
    OutOfRange {
        field: String,
        value: String,
        ty: &'static str,
    },
    #[error("field `{field}`: invalid base58 pubkey ({err})")]
    BadPubkey { field: String, err: String },
    #[error("field `{field}`: pubkey must be 32 bytes, got {got}")]
    BadPubkeyLen { field: String, got: usize },
    #[error("field `{field}`: invalid base64 bytes ({err})")]
    BadBytes { field: String, err: String },
    #[error("field `{field}`: unknown enum variant `{variant}`")]
    UnknownVariant { field: String, variant: String },
    #[error("field `{field}`: array expected {expected} elements, got {got}")]
    ArrayLen {
        field: String,
        expected: usize,
        got: usize,
    },
    #[error("type `{0}` referenced via `defined` not found in IDL types[]")]
    UnknownDefined(String),
    #[error("unsupported IDL type construct: {0}")]
    Unsupported(String),
    #[error("malformed IDL type node: {0}")]
    BadTypeNode(String),
    /// Beyond what the decoder reads: nested too deep, or too many
    /// elements of no width.
    #[error("field `{field}`: {limit}")]
    Limit { field: String, limit: WalkError },
}

/// Encode a full instruction into callable data bytes: the discriminator
/// (8-byte Anchor hash, or the declared `native_discriminator` tag)
/// followed by the args in the IDL's declared order. `args` is a JSON
/// object keyed by the instruction's declared arg names.
///
/// Arg serialization follows the framework: Anchor programs deserialize
/// Borsh; `native` programs (System, Stake, ...) deserialize **bincode**,
/// which is NOT byte-identical to Borsh — strings/bytes carry a u64 length
/// prefix instead of Borsh's u32. Native args therefore route through
/// [`encode_value_native`], which encodes the divergent shapes correctly
/// and fails loud (`Unsupported`) on shapes whose bincode encoding this
/// crate has not verified, rather than ever emitting wrong bytes.
pub fn encode_instruction(
    idl: &Idl,
    instruction: &str,
    args: &Value,
) -> Result<Vec<u8>, EncodeError> {
    let ix = idl
        .instructions
        .iter()
        .find(|i| i.name == instruction)
        .ok_or_else(|| EncodeError::UnknownInstruction(instruction.to_string()))?;

    let arg_defs = ix.args.as_array().ok_or_else(|| {
        EncodeError::BadTypeNode(format!(
            "instruction `{instruction}` args[] is not an array"
        ))
    })?;

    let mut out = match idl.framework {
        crate::Framework::Anchor => idl
            .instruction_discriminator(instruction)
            .expect("known Anchor instruction has a discriminator"),
        crate::Framework::Native => ix.native_discriminator.clone().ok_or_else(|| {
            EncodeError::Unsupported(format!(
                "native instruction `{instruction}` has no native_discriminator"
            ))
        })?,
        framework => {
            return Err(EncodeError::Unsupported(format!(
                "{framework:?} instruction encoding requires an explicit native codec"
            )));
        }
    };
    let native = matches!(idl.framework, crate::Framework::Native);
    // The args are one struct to the decoder: each nests one deeper.
    let mut budget = Budget::default();
    budget.enter().map_err(|limit| EncodeError::Limit {
        field: instruction.to_string(),
        limit,
    })?;
    for def in arg_defs {
        let name = def
            .get("name")
            .and_then(|n| n.as_str())
            .ok_or_else(|| EncodeError::BadTypeNode("instruction arg missing name".to_string()))?;
        let ty = def
            .get("type")
            .ok_or_else(|| EncodeError::BadTypeNode(format!("arg `{name}` missing type")))?;
        let value = args
            .get(name)
            .ok_or_else(|| EncodeError::MissingField(name.to_string()))?;
        if native {
            encode_value_native(&mut out, ty, value, name)?;
        } else {
            encode(idl, &mut budget, &mut out, ty, value, name)?;
        }
    }
    Ok(out)
}

/// Bincode arg encoding for `native`-framework instructions.
///
/// Only shapes whose bincode (fixint, little-endian — the Solana runtime's
/// configuration) encoding is verified are accepted:
/// - fixed-width ints, `bool`, and `pubkey` are byte-identical to Borsh →
///   delegated to [`encode_primitive`];
/// - `string` diverges: bincode length-prefixes with u64, Borsh with u32 —
///   encoded here;
/// - everything else (`bytes`, options, vecs, enums, structs, arrays,
///   `defined` refs) is `Unsupported` until someone verifies its bincode
///   layout. Wrong bytes on a money path are strictly worse than a typed
///   error the agent can route around.
fn encode_value_native(
    out: &mut Vec<u8>,
    type_node: &Value,
    value: &Value,
    field: &str,
) -> Result<(), EncodeError> {
    let Some(prim) = type_node.as_str() else {
        return Err(EncodeError::Unsupported(format!(
            "native (bincode) codec: non-primitive arg type {type_node} — only verified \
             primitives are supported for native-framework instructions"
        )));
    };
    match prim {
        "string" => {
            let s = value.as_str().ok_or_else(|| EncodeError::TypeMismatch {
                field: field.to_string(),
                expected: "string".to_string(),
            })?;
            let bytes = s.as_bytes();
            out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            out.extend_from_slice(bytes);
            Ok(())
        }
        "bool" | "u8" | "u16" | "u32" | "u64" | "u128" | "i8" | "i16" | "i32" | "i64" | "i128"
        | "pubkey" | "publicKey" => encode_primitive(out, prim, value, field),
        other => Err(EncodeError::Unsupported(format!(
            "native (bincode) codec: primitive `{other}` not verified for native-framework \
             instructions"
        ))),
    }
}

/// Encode a single `value` per `type_node`, appending Borsh bytes to `out`.
/// `field` is the JSON path used in error messages. Within the decoder's
/// bounds: what this writes, [`crate::decode_account_fields`] reads back.
pub fn encode_value(
    idl: &Idl,
    out: &mut Vec<u8>,
    type_node: &Value,
    value: &Value,
    field: &str,
) -> Result<(), EncodeError> {
    encode(idl, &mut Budget::default(), out, type_node, value, field)
}

/// [`encode_node`], one value deeper in `budget`.
fn encode(
    idl: &Idl,
    budget: &mut Budget,
    out: &mut Vec<u8>,
    type_node: &Value,
    value: &Value,
    field: &str,
) -> Result<(), EncodeError> {
    let limit = |limit| EncodeError::Limit {
        field: field.to_string(),
        limit,
    };
    budget.enter().map_err(limit)?;
    let encoded = encode_node(idl, budget, out, type_node, value, field);
    budget.leave();
    encoded
}

fn encode_node(
    idl: &Idl,
    b: &mut Budget,
    out: &mut Vec<u8>,
    type_node: &Value,
    value: &Value,
    field: &str,
) -> Result<(), EncodeError> {
    // String primitives: "u8", "bool", "string", "pubkey", ...
    if let Some(prim) = type_node.as_str() {
        return encode_primitive(out, prim, value, field);
    }

    // Container kinds.
    if let Some(kind) = type_node.get("kind").and_then(|k| k.as_str()) {
        return match kind {
            "struct" => encode_struct(idl, b, out, type_node, value, field),
            "enum" => encode_enum(idl, b, out, type_node, value, field),
            other => Err(EncodeError::Unsupported(format!("kind={other}"))),
        };
    }

    // Composite wrappers — exactly one key.
    if let Some(inner) = type_node.get("option") {
        return encode_option(idl, b, out, inner, value, field);
    }
    if let Some(inner) = type_node.get("vec") {
        return encode_vec(idl, b, out, inner, value, field);
    }
    if let Some(arr) = type_node.get("array") {
        return encode_array(idl, b, out, arr, value, field);
    }
    if defined_name(type_node).is_some() {
        let resolved = crate::walker::resolve(&idl.types, type_node).map_err(|e| match e {
            WalkError::UnknownDefined(name) => EncodeError::UnknownDefined(name),
            e => EncodeError::BadTypeNode(e.to_string()),
        })?;
        return encode_node(idl, b, out, resolved, value, field);
    }

    Err(EncodeError::BadTypeNode(type_node.to_string()))
}

/// The elements of a vec or fixed array, each bounded as the decoder
/// bounds it.
fn encode_elements(
    idl: &Idl,
    b: &mut Budget,
    out: &mut Vec<u8>,
    inner: &Value,
    items: &[Value],
    field: &str,
) -> Result<(), EncodeError> {
    for (i, item) in items.iter().enumerate() {
        let (path, start) = (format!("{field}[{i}]"), out.len());
        encode(idl, b, out, inner, item, &path)?;
        (b.element(out.len() - start))
            .map_err(|limit| EncodeError::Limit { field: path, limit })?;
    }
    Ok(())
}

fn encode_primitive(
    out: &mut Vec<u8>,
    prim: &str,
    value: &Value,
    field: &str,
) -> Result<(), EncodeError> {
    let mismatch = |expected: &str| EncodeError::TypeMismatch {
        field: field.to_string(),
        expected: expected.to_string(),
    };
    match prim {
        "bool" => {
            let b = value.as_bool().ok_or_else(|| mismatch("bool"))?;
            out.push(b as u8);
        }
        "u8" => out.push(uint(value, field, "u8", u8::MAX as u128)? as u8),
        "u16" => out.extend_from_slice(
            &(uint(value, field, "u16", u16::MAX as u128)? as u16).to_le_bytes(),
        ),
        "u32" => out.extend_from_slice(
            &(uint(value, field, "u32", u32::MAX as u128)? as u32).to_le_bytes(),
        ),
        "u64" => out.extend_from_slice(
            &(uint(value, field, "u64", u64::MAX as u128)? as u64).to_le_bytes(),
        ),
        "u128" => out.extend_from_slice(&uint(value, field, "u128", u128::MAX)?.to_le_bytes()),
        "i8" => out.push(int(value, field, "i8", i8::MIN as i128, i8::MAX as i128)? as i8 as u8),
        "i16" => out.extend_from_slice(
            &(int(value, field, "i16", i16::MIN as i128, i16::MAX as i128)? as i16).to_le_bytes(),
        ),
        "i32" => out.extend_from_slice(
            &(int(value, field, "i32", i32::MIN as i128, i32::MAX as i128)? as i32).to_le_bytes(),
        ),
        "i64" => out.extend_from_slice(
            &(int(value, field, "i64", i64::MIN as i128, i64::MAX as i128)? as i64).to_le_bytes(),
        ),
        "i128" => {
            out.extend_from_slice(&int(value, field, "i128", i128::MIN, i128::MAX)?.to_le_bytes())
        }
        "string" => {
            let s = value.as_str().ok_or_else(|| mismatch("string"))?;
            let bytes = s.as_bytes();
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        "bytes" => {
            let s = value
                .as_str()
                .ok_or_else(|| mismatch("base64 string (bytes)"))?;
            let bytes = STANDARD
                .decode(s.trim())
                .map_err(|err| EncodeError::BadBytes {
                    field: field.to_string(),
                    err: err.to_string(),
                })?;
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&bytes);
        }
        "pubkey" | "publicKey" => {
            let s = value
                .as_str()
                .ok_or_else(|| mismatch("base58 pubkey string"))?;
            let raw = bs58::decode(s.trim())
                .into_vec()
                .map_err(|err| EncodeError::BadPubkey {
                    field: field.to_string(),
                    err: err.to_string(),
                })?;
            if raw.len() != 32 {
                return Err(EncodeError::BadPubkeyLen {
                    field: field.to_string(),
                    got: raw.len(),
                });
            }
            out.extend_from_slice(&raw);
        }
        other => return Err(EncodeError::Unsupported(format!("primitive={other}"))),
    }
    Ok(())
}

/// Parse an unsigned value: JSON number (any width up to u64) or a decimal
/// string (for the 128-bit case the walker emits as a string).
fn uint(value: &Value, field: &str, ty: &'static str, max: u128) -> Result<u128, EncodeError> {
    let parsed = if let Some(n) = value.as_u64() {
        n as u128
    } else if let Some(s) = value.as_str() {
        s.trim()
            .parse::<u128>()
            .map_err(|_| EncodeError::TypeMismatch {
                field: field.to_string(),
                expected: format!("{ty} (decimal number or string)"),
            })?
    } else {
        return Err(EncodeError::TypeMismatch {
            field: field.to_string(),
            expected: format!("{ty} (unsigned)"),
        });
    };
    if parsed > max {
        return Err(EncodeError::OutOfRange {
            field: field.to_string(),
            value: parsed.to_string(),
            ty,
        });
    }
    Ok(parsed)
}

/// Parse a signed value: JSON number (up to i64) or a decimal string.
fn int(
    value: &Value,
    field: &str,
    ty: &'static str,
    min: i128,
    max: i128,
) -> Result<i128, EncodeError> {
    let parsed = if let Some(n) = value.as_i64() {
        n as i128
    } else if let Some(s) = value.as_str() {
        s.trim()
            .parse::<i128>()
            .map_err(|_| EncodeError::TypeMismatch {
                field: field.to_string(),
                expected: format!("{ty} (decimal number or string)"),
            })?
    } else {
        return Err(EncodeError::TypeMismatch {
            field: field.to_string(),
            expected: format!("{ty} (signed)"),
        });
    };
    if parsed < min || parsed > max {
        return Err(EncodeError::OutOfRange {
            field: field.to_string(),
            value: parsed.to_string(),
            ty,
        });
    }
    Ok(parsed)
}

fn encode_struct(
    idl: &Idl,
    b: &mut Budget,
    out: &mut Vec<u8>,
    node: &Value,
    value: &Value,
    field: &str,
) -> Result<(), EncodeError> {
    let fields = node
        .get("fields")
        .and_then(|f| f.as_array())
        .ok_or_else(|| EncodeError::BadTypeNode("struct missing fields[]".to_string()))?;
    let obj = value.as_object().ok_or_else(|| EncodeError::TypeMismatch {
        field: field.to_string(),
        expected: "object (struct)".to_string(),
    })?;
    for f in fields {
        let f_name = f
            .get("name")
            .and_then(|n| n.as_str())
            .ok_or_else(|| EncodeError::BadTypeNode("struct field missing name".to_string()))?;
        let f_ty = f
            .get("type")
            .ok_or_else(|| EncodeError::BadTypeNode(format!("field `{f_name}` missing type")))?;
        let path = format!("{field}.{f_name}");
        let f_val = obj
            .get(f_name)
            .ok_or_else(|| EncodeError::MissingField(path.clone()))?;
        encode(idl, b, out, f_ty, f_val, &path)?;
    }
    Ok(())
}

fn encode_enum(
    idl: &Idl,
    b: &mut Budget,
    out: &mut Vec<u8>,
    node: &Value,
    value: &Value,
    field: &str,
) -> Result<(), EncodeError> {
    let variants = node
        .get("variants")
        .and_then(|v| v.as_array())
        .ok_or_else(|| EncodeError::BadTypeNode("enum missing variants[]".to_string()))?;

    // C-style: value is the variant name string. Fielded: value is
    // `{ variant, fields }`. Mirror the walker's two output shapes.
    let (variant_name, payload) = if let Some(name) = value.as_str() {
        (name, None)
    } else if let Some(obj) = value.as_object() {
        let name = obj.get("variant").and_then(|n| n.as_str()).ok_or_else(|| {
            EncodeError::TypeMismatch {
                field: field.to_string(),
                expected: "enum variant name or { variant, fields }".to_string(),
            }
        })?;
        (name, obj.get("fields"))
    } else {
        return Err(EncodeError::TypeMismatch {
            field: field.to_string(),
            expected: "enum variant name or { variant, fields }".to_string(),
        });
    };

    let idx = variants
        .iter()
        .position(|v| v.get("name").and_then(|n| n.as_str()) == Some(variant_name))
        .ok_or_else(|| EncodeError::UnknownVariant {
            field: field.to_string(),
            variant: variant_name.to_string(),
        })?;
    if idx > u8::MAX as usize {
        return Err(EncodeError::Unsupported(format!(
            "enum has {} variants; >256 not supported",
            variants.len()
        )));
    }
    out.push(idx as u8);

    // Fielded variant → encode the payload struct-style.
    if let Some(fields) = variants[idx].get("fields").and_then(|f| f.as_array()) {
        let payload =
            payload
                .and_then(|p| p.as_object())
                .ok_or_else(|| EncodeError::TypeMismatch {
                    field: field.to_string(),
                    expected: format!("fields object for variant `{variant_name}`"),
                })?;
        for f in fields {
            let f_name = f.get("name").and_then(|n| n.as_str()).ok_or_else(|| {
                EncodeError::BadTypeNode(format!("variant `{variant_name}` field missing name"))
            })?;
            let f_ty = f.get("type").ok_or_else(|| {
                EncodeError::BadTypeNode(format!(
                    "variant `{variant_name}` field `{f_name}` missing type"
                ))
            })?;
            let path = format!("{field}.{f_name}");
            let f_val = payload
                .get(f_name)
                .ok_or_else(|| EncodeError::MissingField(path.clone()))?;
            encode(idl, b, out, f_ty, f_val, &path)?;
        }
    }
    Ok(())
}

fn encode_option(
    idl: &Idl,
    b: &mut Budget,
    out: &mut Vec<u8>,
    inner: &Value,
    value: &Value,
    field: &str,
) -> Result<(), EncodeError> {
    if value.is_null() {
        out.push(0);
    } else {
        out.push(1);
        encode(idl, b, out, inner, value, field)?;
    }
    Ok(())
}

fn encode_vec(
    idl: &Idl,
    b: &mut Budget,
    out: &mut Vec<u8>,
    inner: &Value,
    value: &Value,
    field: &str,
) -> Result<(), EncodeError> {
    let arr = value.as_array().ok_or_else(|| EncodeError::TypeMismatch {
        field: field.to_string(),
        expected: "array (vec)".to_string(),
    })?;
    out.extend_from_slice(&(arr.len() as u32).to_le_bytes());
    encode_elements(idl, b, out, inner, arr, field)
}

fn encode_array(
    idl: &Idl,
    b: &mut Budget,
    out: &mut Vec<u8>,
    arr_node: &Value,
    value: &Value,
    field: &str,
) -> Result<(), EncodeError> {
    let pair = arr_node
        .as_array()
        .ok_or_else(|| EncodeError::BadTypeNode("array node not a JSON array".to_string()))?;
    if pair.len() != 2 {
        return Err(EncodeError::BadTypeNode(format!(
            "array node has {} entries, expected 2",
            pair.len()
        )));
    }
    let inner = &pair[0];
    let n = pair[1]
        .as_u64()
        .ok_or_else(|| EncodeError::BadTypeNode("array length not a number".to_string()))?
        as usize;
    let arr = value.as_array().ok_or_else(|| EncodeError::TypeMismatch {
        field: field.to_string(),
        expected: format!("array of {n} (fixed)"),
    })?;
    if arr.len() != n {
        return Err(EncodeError::ArrayLen {
            field: field.to_string(),
            expected: n,
            got: arr.len(),
        });
    }
    // Fixed arrays carry NO length prefix (Borsh).
    encode_elements(idl, b, out, inner, arr, field)
}

// --- small helpers mirrored from the walker (kept private to each side) ---

fn defined_name(node: &Value) -> Option<&str> {
    let def = node.get("defined")?;
    if let Some(s) = def.as_str() {
        return Some(s);
    }
    def.get("name").and_then(|n| n.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::walker::decode_account_fields;
    use serde_json::json;

    /// Build an `Idl` with one instruction (name → args) and one account
    /// (`Account` → the given struct type) so we can encode via
    /// `encode_instruction` and round-trip the args body through the walker.
    fn idl_with(ix_name: &str, args: Value, account_type: Value, types: Value) -> Idl {
        Idl::from_value(json!({
            "name": "test",
            "version": "0.1.0",
            "framework": "anchor",
            "instructions": [
                { "name": ix_name, "discriminator": [9,9,9,9,9,9,9,9], "accounts": [], "args": args }
            ],
            "accounts": [
                { "name": "Account", "discriminator": [1,2,3,4,5,6,7,8], "type": account_type }
            ],
            "types": types,
        }))
        .expect("idl parses")
    }

    /// Round-trip an args object: encode it as an instruction, strip the
    /// 8-byte discriminator, and walk it back through the decoder against a
    /// struct built from the same field defs. Assert the decoded JSON equals
    /// the input.
    fn round_trip(fields: Value, args: Value) {
        let idl = idl_with(
            "do_it",
            fields.clone(),
            json!({ "kind": "struct", "fields": fields }),
            json!([]),
        );
        let data = encode_instruction(&idl, "do_it", &args).expect("encode");
        assert_eq!(
            &data[0..8],
            &[9, 9, 9, 9, 9, 9, 9, 9],
            "discriminator prefix"
        );
        let decoded = decode_account_fields(&idl, "Account", &data[8..]).expect("decode");
        assert_eq!(decoded, args, "encode∘decode must be identity");
    }

    #[test]
    fn round_trip_primitives() {
        round_trip(
            json!([
                { "name": "amount", "type": "u64" },
                { "name": "count",  "type": "u32" },
                { "name": "flag",   "type": "bool" },
                { "name": "memo",   "type": "string" },
                { "name": "delta",  "type": "i64" },
            ]),
            json!({ "amount": 1_000_000, "count": 7, "flag": true, "memo": "hi", "delta": -42 }),
        );
    }

    #[test]
    fn round_trip_u128_as_string() {
        // The walker emits u128 as a decimal string; encode must accept it.
        let big = (u64::MAX as u128 + 1).to_string();
        round_trip(
            json!([{ "name": "huge", "type": "u128" }]),
            json!({ "huge": big }),
        );
    }

    #[test]
    fn round_trip_pubkey_and_fixed_array() {
        let key = bs58::encode([7u8; 32]).into_string();
        round_trip(
            json!([
                { "name": "authority", "type": "pubkey" },
                { "name": "seed",      "type": { "array": ["u8", 4] } },
            ]),
            json!({ "authority": key, "seed": [1, 2, 3, 4] }),
        );
    }

    #[test]
    fn round_trip_option_and_vec() {
        round_trip(
            json!([
                { "name": "maybe", "type": { "option": "u64" } },
                { "name": "list",  "type": { "vec": "u32" } },
            ]),
            json!({ "maybe": null, "list": [1, 2, 3] }),
        );
        round_trip(
            json!([{ "name": "maybe", "type": { "option": "u64" } }]),
            json!({ "maybe": 99 }),
        );
    }

    #[test]
    fn round_trip_bytes_base64() {
        round_trip(
            json!([{ "name": "blob", "type": "bytes" }]),
            json!({ "blob": STANDARD.encode([0xde, 0xad, 0xbe, 0xef]) }),
        );
    }

    #[test]
    fn round_trip_enum_cstyle_and_fielded() {
        let types = json!([{
            "name": "Action",
            "type": { "kind": "enum", "variants": [
                { "name": "Pause" },
                { "name": "Swap", "fields": [
                    { "name": "amount_in",  "type": "u64" },
                    { "name": "min_out",    "type": "u64" },
                ]},
            ]}
        }]);
        // C-style
        let idl = idl_with(
            "do_it",
            json!([{ "name": "act", "type": { "defined": "Action" } }]),
            json!({ "kind": "struct", "fields": [{ "name": "act", "type": { "defined": "Action" } }] }),
            types.clone(),
        );
        let data = encode_instruction(&idl, "do_it", &json!({ "act": "Pause" })).unwrap();
        let decoded = decode_account_fields(&idl, "Account", &data[8..]).unwrap();
        assert_eq!(decoded, json!({ "act": "Pause" }));

        // Fielded
        let fielded =
            json!({ "act": { "variant": "Swap", "fields": { "amount_in": 100, "min_out": 95 } } });
        let data = encode_instruction(&idl, "do_it", &fielded).unwrap();
        let decoded = decode_account_fields(&idl, "Account", &data[8..]).unwrap();
        assert_eq!(decoded, fielded);
    }

    #[test]
    fn discriminator_prefix_matches_idl() {
        let idl = idl_with(
            "do_it",
            json!([]),
            json!({ "kind": "struct", "fields": [] }),
            json!([]),
        );
        let data = encode_instruction(&idl, "do_it", &json!({})).unwrap();
        assert_eq!(
            data,
            vec![9, 9, 9, 9, 9, 9, 9, 9],
            "no-arg ix = discriminator only"
        );
    }

    #[test]
    fn native_instruction_uses_variable_width_discriminator() {
        let idl = Idl::from_value(json!({
            "name": "system",
            "version": "1.0.0",
            "framework": "native",
            "instructions": [{
                "name": "transfer",
                "native_discriminator": [2, 0, 0, 0],
                "accounts": [],
                "args": [{ "name": "lamports", "type": "u64" }]
            }]
        }))
        .expect("native IDL parses");

        let data = encode_instruction(&idl, "transfer", &json!({ "lamports": 10_000_000 }))
            .expect("native transfer encodes");

        assert_eq!(&data[..4], &2u32.to_le_bytes());
        assert_eq!(&data[4..], &10_000_000u64.to_le_bytes());
    }

    /// Native (System-style) programs deserialize **bincode**, not Borsh.
    /// The two coincide on fixed-width ints — which is why a transfer-only
    /// test can't catch a codec mix-up — but diverge on strings: bincode
    /// length-prefixes with u64, Borsh with u32. `create_account_with_seed`
    /// carries a `seed: string`, so this pins the exact byte layout the
    /// System Program actually parses.
    #[test]
    fn native_string_args_use_bincode_u64_length_prefix() {
        let base = bs58::encode([7u8; 32]).into_string();
        let owner = bs58::encode([9u8; 32]).into_string();
        let idl = Idl::from_value(json!({
            "name": "system",
            "version": "1.0.0",
            "framework": "native",
            "instructions": [{
                "name": "create_account_with_seed",
                "native_discriminator": [3, 0, 0, 0],
                "accounts": [],
                "args": [
                    { "name": "base", "type": "pubkey" },
                    { "name": "seed", "type": "string" },
                    { "name": "lamports", "type": "u64" },
                    { "name": "space", "type": "u64" },
                    { "name": "owner", "type": "pubkey" }
                ]
            }]
        }))
        .expect("native IDL parses");

        let seed = "marinade-ticket-1";
        let data = encode_instruction(
            &idl,
            "create_account_with_seed",
            &json!({
                "base": base,
                "seed": seed,
                "lamports": 1_500_000u64,
                "space": 88u64,
                "owner": owner
            }),
        )
        .expect("native create_account_with_seed encodes");

        let mut expected = 3u32.to_le_bytes().to_vec();
        expected.extend_from_slice(&[7u8; 32]);
        expected.extend_from_slice(&(seed.len() as u64).to_le_bytes()); // u64, NOT u32
        expected.extend_from_slice(seed.as_bytes());
        expected.extend_from_slice(&1_500_000u64.to_le_bytes());
        expected.extend_from_slice(&88u64.to_le_bytes());
        expected.extend_from_slice(&[9u8; 32]);
        assert_eq!(data, expected);
    }

    /// Unverified shapes under the native codec must fail loud, never emit
    /// Borsh bytes a bincode deserializer would misparse.
    #[test]
    fn native_codec_rejects_unverified_shapes() {
        let idl = Idl::from_value(json!({
            "name": "system",
            "version": "1.0.0",
            "framework": "native",
            "instructions": [{
                "name": "weird",
                "native_discriminator": [9, 0, 0, 0],
                "accounts": [],
                "args": [{ "name": "xs", "type": { "vec": "u8" } }]
            }]
        }))
        .expect("native IDL parses");

        let err = encode_instruction(&idl, "weird", &json!({ "xs": [1, 2] }))
            .expect_err("vec under native codec must be rejected");
        assert!(matches!(err, EncodeError::Unsupported(_)), "got: {err:?}");
    }

    #[test]
    fn shank_instruction_fails_closed_instead_of_using_anchor_hashing() {
        let idl = Idl::from_value(json!({
            "name": "phoenix_v1",
            "version": "0.2.4",
            "framework": "shank",
            "instructions": [
                { "name": "Swap", "accounts": [], "args": [] }
            ]
        }))
        .unwrap();

        let error = encode_instruction(&idl, "Swap", &json!({})).unwrap_err();
        assert!(
            matches!(error, EncodeError::Unsupported(ref message) if message.contains("Shank")),
            "{error}"
        );
    }

    #[test]
    fn missing_arg_and_bad_pubkey_error_with_field_path() {
        let idl = idl_with(
            "do_it",
            json!([{ "name": "authority", "type": "pubkey" }]),
            json!({ "kind": "struct", "fields": [] }),
            json!([]),
        );
        let err = encode_instruction(&idl, "do_it", &json!({})).unwrap_err();
        assert!(matches!(err, EncodeError::MissingField(f) if f == "authority"));

        let err =
            encode_instruction(&idl, "do_it", &json!({ "authority": "not-base58!!" })).unwrap_err();
        assert!(matches!(err, EncodeError::BadPubkey { field, .. } if field == "authority"));
    }

    #[test]
    fn range_check_rejects_overflow() {
        let idl = idl_with(
            "do_it",
            json!([{ "name": "small", "type": "u8" }]),
            json!({ "kind": "struct", "fields": [] }),
            json!([]),
        );
        let err = encode_instruction(&idl, "do_it", &json!({ "small": 300 })).unwrap_err();
        assert!(matches!(err, EncodeError::OutOfRange { ty: "u8", .. }));
    }

    /// RV-SDK3 C6: a type referring to itself is an error, never a stack
    /// overflow.
    #[test]
    fn a_reference_to_itself_is_an_error() {
        let idl = idl_with(
            "do_it",
            json!([{ "name": "a", "type": { "defined": "A" } }]),
            json!({ "kind": "struct", "fields": [] }),
            json!([{ "name": "A", "type": { "defined": "A" } }]),
        );
        let err = encode_instruction(&idl, "do_it", &json!({ "a": 1 })).unwrap_err();
        assert!(matches!(err, EncodeError::BadTypeNode(_)), "{err}");
    }
}
