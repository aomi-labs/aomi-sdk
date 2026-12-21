//! Canonical Solana program schema, instruction decoding, and round-trip-verified encoding.
//!
//! Anchor, Shank, Native, and Codama IDLs normalize into [`ProgramSchema`] via
//! [`ProgramSchema::from_idl`]. Trust and deployment authenticity belong to the
//! host registry outside this stateless codec.

use std::borrow::Cow;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::discriminator::{PrefixMatch, match_longest_prefix};
use crate::encoder::{EncodeError, encode_args};
use crate::types::defined_name;
use crate::walker::decode_args;
use crate::{Framework, Idl, IdlInstruction};

#[derive(Debug, Error)]
pub enum SchemaError {
    #[error("invalid schema: {0}")]
    InvalidSchema(String),
    #[error("instruction `{0}` not found in schema")]
    UnknownInstruction(String),
    #[error("instruction `{0}` is ambiguous, missing a dispatch prefix, or is a wrapper")]
    NotEncodable(String),
    #[error("instruction `{0}` has unknown argument layout")]
    UnknownArgs(String),
    #[error("invalid argument layout: {0}")]
    InvalidLayout(String),
    #[error(transparent)]
    Encode(#[from] EncodeError),
    #[error("encoded bytes failed exact replay: {reasons:?}")]
    ReplayMismatch { reasons: Vec<String> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaFormat {
    Anchor,
    Shank,
    Native,
    Prefix,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramSchema {
    pub program_id: String,
    pub format: SchemaFormat,
    #[serde(default)]
    pub types: Vec<Value>,
    #[serde(default)]
    pub instructions: Vec<InstructionSchema>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstructionSchema {
    pub name: String,
    /// Empty prefixes never participate in dispatch.
    #[serde(default)]
    pub prefix: Vec<u8>,
    /// `None` = unknown; `Some([])` = explicitly no arguments.
    #[serde(default)]
    pub args: Option<Vec<Value>>,
    #[serde(default)]
    pub accounts: Option<Vec<AccountRole>>,
    /// Whether undeclared trailing accounts are permitted (`None` = unknown).
    #[serde(default)]
    pub remaining: Option<bool>,
    #[serde(default)]
    pub data_len: Option<usize>,
    #[serde(default)]
    pub wrapper: Option<WrapperLayout>,
}

/// Proxy/wrapper forwarding layout (max 8 nested layers).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrapperLayout {
    pub inner_program_id: String,
    pub account_offset: usize,
    /// Optional exact start offset of forwarded bytes (right after outer args).
    #[serde(default)]
    pub data_offset: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountRole {
    pub name: String,
    #[serde(default)]
    pub signer: Option<bool>,
    #[serde(default)]
    pub writable: Option<bool>,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMeta {
    pub pubkey: String,
    pub is_signer: bool,
    pub is_writable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstructionAccount {
    #[serde(flatten)]
    pub meta: AccountMeta,
    pub role: Option<AccountRole>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecodeStatus {
    Decoded,
    Partial,
    Ambiguous,
    Undecoded,
}

/// One decoded instruction layer, always preserving raw bytes and accounts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecodedInstruction {
    pub program_id: String,
    pub accounts: Vec<InstructionAccount>,
    pub data: Vec<u8>,
    pub status: DecodeStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    pub name: Option<String>,
    pub args: Option<Value>,
    pub inner: Option<Box<DecodedInstruction>>,
}

fn flatten_account_roles(value: &Value, roles: &mut Vec<AccountRole>) -> Result<(), SchemaError> {
    let entries = value
        .as_array()
        .ok_or_else(|| SchemaError::InvalidSchema("invalid account group".into()))?;
    for entry in entries {
        if let Some(group) = entry.get("accounts") {
            flatten_account_roles(group, roles)?;
            continue;
        }
        let flag =
            |modern: &str, legacy: &str| match entry.get(modern).or_else(|| entry.get(legacy)) {
                Some(v) => v
                    .as_bool()
                    .map(Some)
                    .ok_or_else(|| SchemaError::InvalidSchema(format!("invalid `{modern}` flag"))),
                None => Ok(None),
            };
        let name = entry["name"]
            .as_str()
            .ok_or_else(|| SchemaError::InvalidSchema("missing account name".into()))?;
        roles.push(AccountRole {
            name: name.into(),
            signer: flag("signer", "isSigner")?,
            writable: flag("writable", "isMut")?,
            optional: flag("optional", "isOptional")?.unwrap_or(false),
        });
    }
    Ok(())
}

impl IdlInstruction {
    /// Flatten declared accounts (including nested groups) into consecutive [`AccountRole`]s.
    pub fn account_roles(&self) -> Result<Vec<AccountRole>, SchemaError> {
        if self.accounts.is_null() {
            return Ok(Vec::new());
        }
        let mut roles = Vec::new();
        flatten_account_roles(&self.accounts, &mut roles)?;
        Ok(roles)
    }
}

impl ProgramSchema {
    /// Normalize an Anchor, Shank, Native, or Codama [`Idl`] into a [`ProgramSchema`].
    pub fn from_idl(idl: &Idl) -> Result<Self, SchemaError> {
        let program_id = idl
            .address
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| SchemaError::InvalidSchema("missing program id".into()))?
            .to_owned();
        let instructions = idl
            .instructions
            .iter()
            .map(|ix| {
                let mut accounts = (!ix.accounts.is_null())
                    .then(|| ix.account_roles())
                    .transpose()?;
                // Modern Anchor omits false privileges. Other formats must declare them.
                if idl.framework == Framework::Anchor
                    && let Some(roles) = &mut accounts
                {
                    for role in roles {
                        role.signer.get_or_insert(false);
                        role.writable.get_or_insert(false);
                    }
                }
                let args: Option<Vec<Value>> = serde_json::from_value(ix.args.clone())
                    .map_err(|e| SchemaError::InvalidSchema(e.to_string()))?;
                Ok(InstructionSchema {
                    name: ix.name.clone(),
                    prefix: ix
                        .prefix(idl.framework)
                        .map(|p| p.into_owned())
                        .unwrap_or_default(),
                    args,
                    remaining: accounts.as_ref().map(|_| false),
                    accounts,
                    data_len: None,
                    wrapper: None,
                })
            })
            .collect::<Result<Vec<_>, SchemaError>>()?;
        Ok(Self {
            program_id,
            format: match idl.framework {
                Framework::Anchor => SchemaFormat::Anchor,
                Framework::Shank => SchemaFormat::Shank,
                Framework::Native => SchemaFormat::Native,
                Framework::Codama => SchemaFormat::Prefix,
            },
            types: idl.types.clone(),
            instructions,
        })
    }

    pub fn decode_instruction(&self, accounts: &[AccountMeta], data: &[u8]) -> DecodedInstruction {
        decode_instruction(std::slice::from_ref(self), &self.program_id, accounts, data)
    }

    /// Encode one non-wrapper instruction and verify structural exactness via replay.
    /// Integers may be JSON numbers or canonical decimal strings; see [`Exact`].
    /// Privileges are minimum requirements because callers can pass compiled message
    /// accounts whose signer and writable bits are shared across instructions.
    pub fn encode_instruction(
        &self,
        name: &str,
        args: &Value,
        accounts: &[AccountMeta],
    ) -> Result<Vec<u8>, SchemaError> {
        let mut matching = self.instructions.iter().filter(|ix| ix.name == name);
        let ix = matching
            .next()
            .ok_or_else(|| SchemaError::UnknownInstruction(name.into()))?;
        if matching.next().is_some() || ix.prefix.is_empty() || ix.wrapper.is_some() {
            return Err(SchemaError::NotEncodable(name.into()));
        }
        let fields = ix
            .args
            .as_deref()
            .ok_or_else(|| SchemaError::UnknownArgs(name.into()))?;
        let native = self.format == SchemaFormat::Native;
        validate_fields(&self.types, native, fields)?;

        let mut bytes = ix.prefix.clone();
        encode_args(&self.types, native, fields, args, &mut bytes)?;

        let replay = self.decode_instruction(accounts, &bytes);
        let same_args = replay.args.as_ref().map(Exact) == Some(Exact(args));
        if replay.status != DecodeStatus::Decoded
            || replay.name.as_deref() != Some(name)
            || !same_args
        {
            let mut reasons = replay.reasons;
            if replay.name.as_deref() != Some(name) {
                reasons.push("instruction name changed on replay".into());
            }
            if !same_args {
                reasons.push("arguments differ from canonical decoded values".into());
            }
            return Err(SchemaError::ReplayMismatch { reasons });
        }
        Ok(bytes)
    }
}

/// JSON equality where an integer and its canonical decimal string are the same value.
/// The decoder emits 64-bit integers as numbers and wider ones as strings, while
/// callers without exact 64-bit numbers (JavaScript) send strings. Non-canonical
/// spellings (`"01"`, `"+1"`, `"-0"`, `" 1"`) never match.
#[derive(Clone, Copy)]
struct Exact<'a>(&'a Value);

impl PartialEq for Exact<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self.0, other.0) {
            (Value::Number(n), Value::String(s)) | (Value::String(s), Value::Number(n)) => {
                (n.is_u64() || n.is_i64()) && *s == n.to_string()
            }
            (Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| Exact(x) == Exact(y))
            }
            (Value::Object(a), Value::Object(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, x)| b.get(k).is_some_and(|y| Exact(x) == Exact(y)))
            }
            (a, b) => a == b,
        }
    }
}

/// Decode a resolved instruction against `schemas` (longest nonempty prefix wins).
pub fn decode_instruction(
    schemas: &[ProgramSchema],
    program_id: &str,
    accounts: &[AccountMeta],
    data: &[u8],
) -> DecodedInstruction {
    decode(schemas, program_id, accounts, data, 0)
}

impl DecodedInstruction {
    fn check_accounts(&mut self, ix: &InstructionSchema, anchor: bool) {
        let Some(roles) = &ix.accounts else {
            self.reasons.push("unknown account layout".into());
            return;
        };
        if ix.remaining.is_none() {
            self.reasons.push("unknown remaining account policy".into());
        }
        if self.accounts.len() > roles.len() && ix.remaining != Some(true) {
            self.reasons.push(format!(
                "unexpected remaining accounts after slot {}",
                roles.len()
            ));
        }
        for (i, role) in roles.iter().enumerate() {
            if role.name.trim().is_empty() || role.signer.is_none() || role.writable.is_none() {
                self.reasons.push(format!("incomplete account role {i}"));
            }
            let Some(actual) = self.accounts.get_mut(i) else {
                if !role.optional {
                    self.reasons.push(format!("missing required account {i}"));
                }
                continue;
            };
            if anchor && role.optional && actual.meta.pubkey == self.program_id {
                // Anchor's absence marker occupies a slot but supplies no account.
                continue;
            }
            actual.role = Some(role.clone());
            if role.signer == Some(true) && !actual.meta.is_signer {
                self.reasons.push(format!("missing signer at {i}"));
            }
            if role.writable == Some(true) && !actual.meta.is_writable {
                self.reasons.push(format!("missing writable at {i}"));
            }
        }
    }
}

fn decode(
    schemas: &[ProgramSchema],
    program_id: &str,
    accounts: &[AccountMeta],
    data: &[u8],
    depth: usize,
) -> DecodedInstruction {
    let mut out = DecodedInstruction {
        program_id: program_id.into(),
        accounts: accounts
            .iter()
            .cloned()
            .map(|meta| InstructionAccount { meta, role: None })
            .collect(),
        data: data.to_vec(),
        status: DecodeStatus::Undecoded,
        reasons: Vec::new(),
        name: None,
        args: None,
        inner: None,
    };

    let candidates = schemas
        .iter()
        .filter(|s| s.program_id == program_id && !program_id.trim().is_empty())
        .flat_map(|s| s.instructions.iter().map(move |ix| (s, ix)));

    let (schema, ix, prefix_len) = match match_longest_prefix(candidates, data, |(_, ix)| {
        Some(Cow::Borrowed(ix.prefix.as_slice()))
    }) {
        PrefixMatch::Matched {
            item: (schema, ix),
            prefix,
        } => (schema, ix, prefix.len()),
        PrefixMatch::Ambiguous { .. } => {
            out.status = DecodeStatus::Ambiguous;
            out.reasons.push("multiple longest prefixes".into());
            return out;
        }
        PrefixMatch::None => {
            out.reasons.push("no matching program and prefix".into());
            return out;
        }
    };

    out.name = Some(ix.name.clone());
    out.status = DecodeStatus::Partial;
    if ix.name.trim().is_empty() {
        out.reasons.push("missing instruction name".into());
    }
    out.check_accounts(ix, schema.format == SchemaFormat::Anchor);
    if let Some(expected) = ix.data_len
        && expected != data.len()
    {
        out.reasons
            .push(format!("expected {expected} bytes, got {}", data.len()));
    }
    let Some(fields) = &ix.args else {
        out.reasons.push("unknown argument layout".into());
        return out;
    };

    let native = schema.format == SchemaFormat::Native;
    let decoded =
        decode_args(&schema.types, native, fields, &data[prefix_len..]).map_err(|e| e.to_string());

    match decoded {
        Err(reason) => out.reasons.push(reason),
        Ok((args, tail)) => {
            out.args = Some(args);
            if let Some(w) = &ix.wrapper {
                if depth >= 8 {
                    out.reasons.push("wrapper depth exceeded".into());
                } else if tail.is_empty()
                    || w.data_offset
                        .is_some_and(|off| data.len() - tail.len() != off)
                    || w.account_offset > accounts.len()
                    || w.inner_program_id.trim().is_empty()
                {
                    out.reasons
                        .push("invalid wrapper boundary or program".into());
                } else {
                    out.inner = Some(Box::new(decode(
                        schemas,
                        &w.inner_program_id,
                        &accounts[w.account_offset..],
                        tail,
                        depth + 1,
                    )));
                }
            } else if !tail.is_empty() {
                out.reasons.push(format!("{} trailing bytes", tail.len()));
            }
        }
    }

    if out.reasons.is_empty() {
        out.status = DecodeStatus::Decoded;
    }
    out
}

/// Validate all reachable type declarations (including unvisited `None`/empty branches)
/// and bound cyclic or exponential `defined` type expansion.
pub(crate) fn validate_fields(
    types: &[Value],
    native: bool,
    fields: &[Value],
) -> Result<(), SchemaError> {
    validate_layout(types, native, fields, false)
}

/// An account may contain a recursive struct behind an option. Its runtime
/// depth is bounded by the value codec. Instruction layouts remain acyclic.
pub(crate) fn validate_account(types: &[Value], node: &Value) -> Result<(), SchemaError> {
    let field = serde_json::json!({"name":"value","type":node});
    validate_layout(types, false, &[field], true)
}

fn validate_layout(
    types: &[Value],
    native: bool,
    fields: &[Value],
    account: bool,
) -> Result<(), SchemaError> {
    struct LayoutBudget {
        left: usize,
        checked: Option<BTreeSet<String>>,
    }

    fn named(
        entries: &[Value],
        variants: bool,
        types: &[Value],
        native: bool,
        depth: usize,
        budget: &mut LayoutBudget,
    ) -> Result<(), SchemaError> {
        let mut names = BTreeSet::new();
        for e in entries {
            let name = e["name"]
                .as_str()
                .ok_or_else(|| SchemaError::InvalidLayout("missing field name".into()))?;
            if name.trim().is_empty() || !names.insert(name) {
                return Err(SchemaError::InvalidLayout(format!(
                    "invalid or duplicate name {name}"
                )));
            }
            if variants {
                if let Some(f) = e.get("fields") {
                    let f = f.as_array().ok_or_else(|| {
                        SchemaError::InvalidLayout("invalid variant fields".into())
                    })?;
                    if crate::types::tuple_fields(f) {
                        for ty in f {
                            check(ty, types, native, depth, budget)?;
                        }
                    } else {
                        named(f, false, types, native, depth, budget)?;
                    }
                }
            } else {
                check(&e["type"], types, native, depth, budget)?;
            }
        }
        Ok(())
    }

    fn check(
        node: &Value,
        types: &[Value],
        native: bool,
        depth: usize,
        budget: &mut LayoutBudget,
    ) -> Result<(), SchemaError> {
        if depth >= 32 || budget.left == 0 {
            return Err(SchemaError::InvalidLayout("layout expansion limit".into()));
        }
        budget.left -= 1;
        if !crate::types::supported_layout(node) {
            return Err(SchemaError::InvalidLayout(
                "unsupported serialization".into(),
            ));
        }
        if let Some(ty) = node.as_str() {
            return match ty {
                "u8" | "u16" | "u32" | "u64" | "u128" | "i8" | "i16" | "i32" | "i64" | "i128"
                | "bool" | "string" | "publicKey" | "pubkey" => Ok(()),
                "bytes" if !native => Ok(()),
                _ => Err(SchemaError::InvalidLayout(format!(
                    "unsupported primitive {ty}"
                ))),
            };
        }
        if native && node["kind"] != "struct" && node.get("defined").is_none() {
            return Err(SchemaError::InvalidLayout(
                "unsupported native layout".into(),
            ));
        }
        let obj = node
            .as_object()
            .ok_or_else(|| SchemaError::InvalidLayout("invalid argument type".into()))?;
        let d = depth + 1;
        if obj.contains_key("kind")
            && !["option", "vec", "array", "defined"]
                .iter()
                .any(|k| obj.contains_key(*k))
        {
            return match node["kind"].as_str() {
                Some("struct") => named(
                    node["fields"].as_array().ok_or_else(|| {
                        SchemaError::InvalidLayout("missing struct fields".into())
                    })?,
                    false,
                    types,
                    native,
                    d,
                    budget,
                ),
                Some("enum") => {
                    let v = node["variants"].as_array().ok_or_else(|| {
                        SchemaError::InvalidLayout("missing enum variants".into())
                    })?;
                    if !(1..=256).contains(&v.len()) {
                        return Err(SchemaError::InvalidLayout("invalid variant count".into()));
                    }
                    named(v, true, types, native, d, budget)
                }
                _ => Err(SchemaError::InvalidLayout("unsupported kind".into())),
            };
        }
        if obj.len() != 1 {
            return Err(SchemaError::InvalidLayout(
                "invalid type declaration".into(),
            ));
        }
        if let Some(inner) = node.get("option").or_else(|| node.get("vec")) {
            return check(inner, types, native, d, budget);
        }
        if let Some(a) = node.get("array").and_then(Value::as_array)
            && a.len() == 2
            && a[1].as_u64().is_some_and(|n| u32::try_from(n).is_ok())
        {
            return check(&a[0], types, native, d, budget);
        }
        if let Some(name) = defined_name(node) {
            let mut m = types.iter().filter(|t| t["name"] == name);
            let def = m
                .next()
                .ok_or_else(|| SchemaError::InvalidLayout(format!("unknown type {name}")))?;
            if m.next().is_some() {
                return Err(SchemaError::InvalidLayout(format!("duplicate type {name}")));
            }
            if !crate::types::supported_layout(def) {
                return Err(SchemaError::InvalidLayout(format!(
                    "unsupported serialization for {name}"
                )));
            }
            if let Some(checked) = budget.checked.as_mut()
                && !checked.insert(name.to_owned())
            {
                return Ok(());
            }
            return check(def.get("type").unwrap_or(def), types, native, d, budget);
        }
        Err(SchemaError::InvalidLayout(
            "invalid type declaration".into(),
        ))
    }

    named(
        fields,
        false,
        types,
        native,
        0,
        &mut LayoutBudget {
            left: 4096,
            checked: account.then(BTreeSet::new),
        },
    )
}
