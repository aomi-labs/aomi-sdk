//! Canonical Solana program schema, instruction decoding, and checked encoding.
//!
//! Anchor, Shank, Native, and Codama IDLs normalize into [`ProgramSchema`] via
//! [`ProgramSchema::from_idl`]. Instruction decoding and encoding both run
//! through this single representation; trust and deployment authenticity belong
//! to the host registry outside this crate.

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

/// Failures returned when importing a [`ProgramSchema`] or encoding an instruction.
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

/// Wire encoding conventions for a [`ProgramSchema`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaFormat {
    Anchor,
    Shank,
    Native,
    Prefix,
}

/// Canonical stateless layout for one Solana program's instructions.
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

/// Layout of one instruction inside a [`ProgramSchema`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstructionSchema {
    pub name: String,
    /// Empty prefixes never participate in dispatch.
    #[serde(default)]
    pub prefix: Vec<u8>,
    /// `None` means unknown. `Some([])` explicitly declares no arguments.
    #[serde(default)]
    pub args: Option<Vec<Value>>,
    #[serde(default)]
    pub accounts: Option<Vec<AccountRole>>,
    /// Whether undeclared trailing accounts are permitted (`None` = unknown).
    #[serde(default)]
    pub remaining: Option<bool>,
    /// Optional exact byte length including prefix and any inner instruction.
    #[serde(default)]
    pub data_len: Option<usize>,
    #[serde(default)]
    pub wrapper: Option<WrapperLayout>,
}

/// Forwarding layout for an outer proxy/wrapper instruction.
///
/// Bytes after the outer discriminator and its declared arguments form a
/// complete instruction for `inner_program_id`. At most 8 nested wrappers are
/// opened; deeper layers retain their raw bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrapperLayout {
    pub inner_program_id: String,
    /// Index of the first forwarded account in the outer instruction.
    pub account_offset: usize,
    /// Optional exact byte offset where forwarded bytes begin (right after outer args).
    #[serde(default)]
    pub data_offset: Option<usize>,
}

/// One account slot declared by a schema or IDL.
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

/// One resolved transaction account. The transaction message determines these privileges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMeta {
    pub pubkey: String,
    pub is_signer: bool,
    pub is_writable: bool,
}

/// One resolved transaction account paired with its matched schema role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstructionAccount {
    #[serde(flatten)]
    pub meta: AccountMeta,
    /// Absent for remaining accounts and unmatched instructions.
    pub role: Option<AccountRole>,
}

/// Outcome of decoding one instruction layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecodeStatus {
    Decoded,
    Partial,
    Ambiguous,
    Undecoded,
}

/// One decoded instruction, preserving original bytes and accounts at every layer.
///
/// `status` describes this layer only; inspect `inner` separately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecodedInstruction {
    pub program_id: String,
    pub accounts: Vec<InstructionAccount>,
    pub data: Vec<u8>,
    pub status: DecodeStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// Recognized prefix keeps its name even when arguments or accounts fail validation.
    pub name: Option<String>,
    /// Named arguments decoded from the body, when parsing succeeded.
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
                    .ok_or_else(|| SchemaError::InvalidSchema(format!("invalid `{modern}` flag"))),
                None => Ok(false),
            };
        let name = entry["name"]
            .as_str()
            .ok_or_else(|| SchemaError::InvalidSchema("missing account name".into()))?;
        roles.push(AccountRole {
            name: name.into(),
            signer: Some(flag("signer", "isSigner")?),
            writable: Some(flag("writable", "isMut")?),
            optional: flag("optional", "isOptional")?,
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
    ///
    /// Imported account lists describe fixed slots (`remaining: Some(false)`).
    /// Set `remaining` explicitly on instructions that accept trailing remaining accounts.
    pub fn from_idl(idl: &Idl) -> Result<Self, SchemaError> {
        let program_id = idl
            .address
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| SchemaError::InvalidSchema("missing program id".into()))?
            .to_owned();
        let mut instructions = Vec::with_capacity(idl.instructions.len());
        for ix in &idl.instructions {
            let accounts = if ix.accounts.is_null() {
                None
            } else {
                Some(ix.account_roles()?)
            };
            let args: Option<Vec<Value>> = serde_json::from_value(ix.args.clone())
                .map_err(|e| SchemaError::InvalidSchema(e.to_string()))?;
            instructions.push(InstructionSchema {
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
            });
        }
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

    /// Attach a [`WrapperLayout`] to the named instruction in this schema.
    pub fn with_wrapper(
        mut self,
        instruction: &str,
        wrapper: WrapperLayout,
    ) -> Result<Self, SchemaError> {
        let ix = self
            .instructions
            .iter_mut()
            .find(|ix| ix.name == instruction)
            .ok_or_else(|| SchemaError::UnknownInstruction(instruction.into()))?;
        ix.wrapper = Some(wrapper);
        Ok(self)
    }

    /// Decode an instruction targeting this schema's program.
    pub fn decode_instruction(&self, accounts: &[AccountMeta], data: &[u8]) -> DecodedInstruction {
        decode_instruction(std::slice::from_ref(self), &self.program_id, accounts, data)
    }

    /// Encode one non-wrapper instruction and verify it via exact round-trip replay.
    ///
    /// This enforces structural validity only (layout, prefix, lengths, argument
    /// round-trip, and account requirements). Trust and deployment verification
    /// must be enforced by the host before selecting the schema.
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
        if replay.status != DecodeStatus::Decoded
            || replay.name.as_deref() != Some(name)
            || replay.args.as_ref() != Some(args)
        {
            return Err(SchemaError::ReplayMismatch {
                reasons: replay.reasons,
            });
        }
        Ok(bytes)
    }
}

/// Decode a resolved instruction against `schemas`.
///
/// The longest nonempty matching prefix wins across all schemas for `program_id`.
/// Ties never depend on input order and return [`DecodeStatus::Ambiguous`].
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
            actual.role = Some(role.clone());
            // Anchor encodes omitted optional accounts by passing the program id itself.
            if anchor && role.optional && actual.meta.pubkey == self.program_id {
                continue;
            }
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
    let decoded = validate_fields(&schema.types, native, fields)
        .map_err(|e| e.to_string())
        .and_then(|()| {
            decode_args(&schema.types, native, fields, &data[prefix_len..])
                .map_err(|e| e.to_string())
        });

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

/// Validate all reachable field type declarations (including unvisited branches
/// such as `None` options and empty vectors) and bound cyclic or exponential
/// `defined` type expansion.
fn validate_fields(types: &[Value], native: bool, fields: &[Value]) -> Result<(), SchemaError> {
    fn err(msg: impl Into<String>) -> SchemaError {
        SchemaError::InvalidLayout(msg.into())
    }

    fn named(
        entries: &[Value],
        variants: bool,
        types: &[Value],
        native: bool,
        depth: usize,
        budget: &mut usize,
    ) -> Result<(), SchemaError> {
        let mut names = BTreeSet::new();
        for entry in entries {
            let name = entry["name"]
                .as_str()
                .ok_or_else(|| err("missing field name"))?;
            if name.trim().is_empty() || !names.insert(name) {
                return Err(err(format!("invalid or duplicate name {name}")));
            }
            if variants {
                if let Some(fields) = entry.get("fields") {
                    let fields = fields
                        .as_array()
                        .ok_or_else(|| err("invalid variant fields"))?;
                    named(fields, false, types, native, depth, budget)?;
                }
            } else {
                check(&entry["type"], types, native, depth, budget)?;
            }
        }
        Ok(())
    }

    fn check(
        node: &Value,
        types: &[Value],
        native: bool,
        depth: usize,
        budget: &mut usize,
    ) -> Result<(), SchemaError> {
        if depth >= 32 || *budget == 0 {
            return Err(err("layout expansion limit"));
        }
        *budget -= 1;
        if let Some(ty) = node.as_str() {
            return match ty {
                "u8" | "u16" | "u32" | "u64" | "u128" | "i8" | "i16" | "i32" | "i64" | "i128"
                | "bool" | "string" | "publicKey" | "pubkey" => Ok(()),
                "bytes" if !native => Ok(()),
                _ => Err(err(format!("unsupported primitive {ty}"))),
            };
        }
        if native {
            return Err(err("unsupported native layout"));
        }
        let object = node
            .as_object()
            .ok_or_else(|| err("invalid argument type"))?;
        let depth = depth + 1;
        if object.contains_key("kind")
            && !["option", "vec", "array", "defined"]
                .iter()
                .any(|k| object.contains_key(*k))
        {
            return match node["kind"].as_str() {
                Some("struct") => {
                    let fields = node["fields"]
                        .as_array()
                        .ok_or_else(|| err("missing struct fields"))?;
                    named(fields, false, types, native, depth, budget)
                }
                Some("enum") => {
                    let variants = node["variants"]
                        .as_array()
                        .ok_or_else(|| err("missing enum variants"))?;
                    if !(1..=256).contains(&variants.len()) {
                        return Err(err("invalid variant count"));
                    }
                    named(variants, true, types, native, depth, budget)
                }
                _ => Err(err("unsupported kind")),
            };
        }
        if object.len() != 1 {
            return Err(err("invalid type declaration"));
        }
        if let Some(inner) = node.get("option").or_else(|| node.get("vec")) {
            return check(inner, types, native, depth, budget);
        }
        if let Some(array) = node.get("array").and_then(Value::as_array)
            && array.len() == 2
            && array[1].as_u64().is_some_and(|n| u32::try_from(n).is_ok())
        {
            return check(&array[0], types, native, depth, budget);
        }
        if let Some(name) = defined_name(node) {
            let mut matching = types.iter().filter(|t| t["name"] == name);
            let def = matching
                .next()
                .ok_or_else(|| err(format!("unknown type {name}")))?;
            if matching.next().is_some() {
                return Err(err(format!("duplicate type {name}")));
            }
            return check(def.get("type").unwrap_or(def), types, native, depth, budget);
        }
        Err(err("invalid type declaration"))
    }

    named(fields, false, types, native, 0, &mut 4096)
}
