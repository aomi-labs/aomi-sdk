//! Portable layouts for replaying resolved instructions. Provenance is a
//! caller assertion. Only the host can supply an independent trusted layout.

use crate::{
    AccountMeta, Framework, Idl, encode_value, encoder::encode_value_native, walker::decode_args,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaFormat {
    Anchor,
    Shank,
    Native,
    Prefix,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    #[default]
    Candidate,
    Verified,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramSchema {
    pub program_id: String,
    pub format: SchemaFormat,
    #[serde(default)]
    pub provenance: Provenance,
    /// Caller-defined identity binding this layout to one deployment.
    pub deployment: Option<String>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    #[serde(default)]
    pub unconfirmed_fields: Vec<String>,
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
    /// None means unknown. Some([]) explicitly declares no arguments.
    pub args: Option<Vec<Value>>,
    pub accounts: Option<Vec<SchemaAccount>>,
    /// Can undeclared trailing accounts be supplied?
    pub remaining: Option<bool>,
    /// Exact length including prefix and any inner instruction.
    pub data_len: Option<usize>,
    pub wrapper: Option<WrapperSchema>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrapperSchema {
    pub inner_program_id: String,
    pub account_offset: usize,
    /// Absolute start of forwarded bytes, immediately after outer arguments.
    pub data_offset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaAccount {
    pub name: String,
    pub signer: Option<bool>,
    pub writable: Option<bool>,
    #[serde(default)]
    pub optional: bool,
}

fn import_roles(value: &Value, roles: &mut Vec<SchemaAccount>) -> Result<(), String> {
    for entry in value.as_array().ok_or("invalid account group")? {
        if let Some(group) = entry.get("accounts") {
            import_roles(group, roles)?;
            continue;
        }
        let flag = |name: &str, legacy: &str| match entry.get(name).or_else(|| entry.get(legacy)) {
            Some(v) => v.as_bool().ok_or_else(|| format!("invalid {name}")),
            None => Ok(false),
        };
        roles.push(SchemaAccount {
            name: entry["name"].as_str().ok_or("missing account name")?.into(),
            signer: Some(flag("signer", "isSigner")?),
            writable: Some(flag("writable", "isMut")?),
            optional: flag("optional", "isOptional")?,
        });
    }
    Ok(())
}

impl ProgramSchema {
    /// Import dispatch and argument definitions without asserting trust.
    /// Imported account lists describe fixed slots. Set remaining explicitly
    /// for instructions that accept additional accounts.
    pub fn from_idl(idl: &Idl) -> Result<Self, String> {
        let mut instructions = Vec::new();
        for ix in &idl.instructions {
            let accounts = if ix.accounts.is_null() {
                None
            } else {
                let mut roles = Vec::new();
                import_roles(&ix.accounts, &mut roles)?;
                Some(roles)
            };
            instructions.push(InstructionSchema {
                name: ix.name.clone(),
                prefix: ix
                    .prefix(idl.framework)
                    .map(|p| p.into_owned())
                    .unwrap_or_default(),
                args: serde_json::from_value(ix.args.clone()).map_err(|e| e.to_string())?,
                remaining: accounts.as_ref().map(|_| false),
                accounts,
                wrapper: None,
                data_len: None,
            });
        }
        Ok(Self {
            program_id: idl.address.clone().ok_or("missing program id")?,
            format: match idl.framework {
                Framework::Anchor => SchemaFormat::Anchor,
                Framework::Shank => SchemaFormat::Shank,
                Framework::Native => SchemaFormat::Native,
                Framework::Codama => SchemaFormat::Prefix,
            },
            provenance: Provenance::Candidate,
            deployment: None,
            evidence_refs: vec![],
            unconfirmed_fields: vec![],
            types: idl.types.clone(),
            instructions,
        })
    }

    fn codec(&self) -> Idl {
        Idl {
            address: Some(self.program_id.clone()),
            name: String::new(),
            version: String::new(),
            spec: None,
            description: None,
            framework: match self.format {
                SchemaFormat::Native => Framework::Native,
                SchemaFormat::Anchor => Framework::Anchor,
                SchemaFormat::Shank => Framework::Shank,
                SchemaFormat::Prefix => Framework::Codama,
            },
            types: self.types.clone(),
            instructions: vec![],
            accounts: vec![],
            errors: vec![],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaStatus {
    Decoded,
    Partial,
    Ambiguous,
    Undecoded,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaDecodedAccount {
    #[serde(flatten)]
    pub meta: AccountMeta,
    pub role: Option<SchemaAccount>,
}

/// Raw input is retained at every layer. Status describes this layer only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaDecode {
    pub program_id: String,
    pub data: Vec<u8>,
    pub accounts: Vec<SchemaDecodedAccount>,
    pub status: SchemaStatus,
    pub reasons: Vec<String>,
    pub name: Option<String>,
    pub args: Option<Value>,
    pub inner: Option<Box<SchemaDecode>>,
    pub provenance: Option<Provenance>,
    pub format: Option<SchemaFormat>,
    pub deployment: Option<String>,
    pub evidence_refs: Vec<String>,
    pub unconfirmed_fields: Vec<String>,
    pub declared_accounts: Option<Vec<SchemaAccount>>,
    pub remaining: Option<bool>,
    pub data_len: Option<usize>,
}

impl SchemaDecode {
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

/// Longest nonempty dispatch prefix wins. Ties never depend on input order.
pub fn decode_instruction(
    schemas: &[ProgramSchema],
    program_id: &str,
    accounts: &[AccountMeta],
    data: &[u8],
) -> SchemaDecode {
    decode(schemas, program_id, accounts, data, 0)
}

/// Replay without modifying the schema or granting any new trust.
pub fn replay_candidate(
    schema: &ProgramSchema,
    accounts: &[AccountMeta],
    data: &[u8],
) -> SchemaDecode {
    decode_instruction(
        std::slice::from_ref(schema),
        &schema.program_id,
        accounts,
        data,
    )
}

fn decode(
    schemas: &[ProgramSchema],
    program_id: &str,
    accounts: &[AccountMeta],
    data: &[u8],
    depth: usize,
) -> SchemaDecode {
    let mut out = SchemaDecode {
        program_id: program_id.into(),
        data: data.to_vec(),
        accounts: accounts
            .iter()
            .cloned()
            .map(|meta| SchemaDecodedAccount { meta, role: None })
            .collect(),
        status: SchemaStatus::Undecoded,
        reasons: vec![],
        name: None,
        args: None,
        inner: None,
        provenance: None,
        format: None,
        deployment: None,
        evidence_refs: vec![],
        unconfirmed_fields: vec![],
        declared_accounts: None,
        remaining: None,
        data_len: None,
    };
    let mut longest = 0;
    let mut winner = None;
    for schema in schemas
        .iter()
        .filter(|s| s.program_id == program_id && !program_id.trim().is_empty())
    {
        for ix in &schema.instructions {
            let n = ix.prefix.len();
            if n > 0 && n >= longest && data.starts_with(&ix.prefix) {
                winner = (n > longest).then_some((schema, ix));
                longest = n;
            }
        }
    }
    let Some((schema, ix)) = winner else {
        if longest > 0 {
            out.status = SchemaStatus::Ambiguous;
            out.reasons.push("multiple longest prefixes".into());
        } else {
            out.reasons.push("no matching program and prefix".into());
        }
        return out;
    };
    out.name = Some(ix.name.clone());
    out.format = Some(schema.format);
    out.provenance = Some(schema.provenance);
    out.deployment = schema.deployment.clone();
    out.evidence_refs = schema.evidence_refs.clone();
    out.unconfirmed_fields = schema.unconfirmed_fields.clone();
    out.declared_accounts = ix.accounts.clone();
    out.remaining = ix.remaining;
    out.data_len = ix.data_len;
    out.status = SchemaStatus::Partial;
    if ix.name.trim().is_empty() {
        out.reasons.push("missing instruction name".into());
    }
    if !schema.unconfirmed_fields.is_empty() {
        out.reasons.push("unconfirmed fields".into());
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
    let codec = schema.codec();
    let decoded = validate_fields(&codec, fields)
        .and_then(|()| decode_args(&codec, fields, &data[longest..]).map_err(|e| e.to_string()));
    match decoded {
        Err(reason) => out.reasons.push(reason),
        Ok((args, tail)) => {
            out.args = Some(args);
            if let Some(w) = &ix.wrapper {
                if depth >= 8 {
                    out.reasons.push("wrapper depth exceeded".into());
                } else if tail.is_empty()
                    || data.len() - tail.len() != w.data_offset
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
        out.status = SchemaStatus::Decoded;
    }
    out
}

// Validate unvisited branches too (None options and empty vectors). Bound
// expansion of cyclic or exponentially repeated defined types before encoding.
fn validate_fields(idl: &Idl, fields: &[Value]) -> Result<(), String> {
    fn named(
        entries: &[Value],
        variants: bool,
        idl: &Idl,
        depth: usize,
        budget: &mut usize,
    ) -> Result<(), String> {
        let mut names = std::collections::BTreeSet::new();
        for entry in entries {
            let name = entry["name"].as_str().ok_or("missing field name")?;
            if name.trim().is_empty() || !names.insert(name) {
                return Err(format!("invalid or duplicate name {name}"));
            }
            if variants {
                if let Some(fields) = entry.get("fields") {
                    named(
                        fields.as_array().ok_or("invalid variant fields")?,
                        false,
                        idl,
                        depth,
                        budget,
                    )?;
                }
            } else {
                check(&entry["type"], idl, depth, budget)?;
            }
        }
        Ok(())
    }
    fn check(node: &Value, idl: &Idl, depth: usize, budget: &mut usize) -> Result<(), String> {
        if depth >= 32 || *budget == 0 {
            return Err("layout expansion limit".into());
        }
        *budget -= 1;
        if let Some(ty) = node.as_str() {
            return match ty {
                "u8" | "u16" | "u32" | "u64" | "u128" | "i8" | "i16" | "i32" | "i64" | "i128"
                | "bool" | "string" | "publicKey" | "pubkey" => Ok(()),
                "bytes" if idl.framework != Framework::Native => Ok(()),
                _ => Err(format!("unsupported primitive {ty}")),
            };
        }
        if idl.framework == Framework::Native {
            return Err("unsupported native layout".into());
        }
        let object = node.as_object().ok_or("invalid argument type")?;
        let depth = depth + 1;
        if object.contains_key("kind")
            && !["option", "vec", "array", "defined"]
                .iter()
                .any(|k| object.contains_key(*k))
        {
            return match node["kind"].as_str() {
                Some("struct") => named(
                    node["fields"].as_array().ok_or("missing struct fields")?,
                    false,
                    idl,
                    depth,
                    budget,
                ),
                Some("enum") => {
                    let variants = node["variants"].as_array().ok_or("missing enum variants")?;
                    if !(1..=256).contains(&variants.len()) {
                        return Err("invalid variant count".into());
                    }
                    named(variants, true, idl, depth, budget)
                }
                _ => Err("unsupported kind".into()),
            };
        }
        if object.len() != 1 {
            return Err("invalid type declaration".into());
        }
        if let Some(inner) = node.get("option").or_else(|| node.get("vec")) {
            return check(inner, idl, depth, budget);
        }
        if let Some(array) = node.get("array").and_then(Value::as_array)
            && array.len() == 2
            && array[1].as_u64().is_some_and(|n| u32::try_from(n).is_ok())
        {
            return check(&array[0], idl, depth, budget);
        }
        if let Some(name) = node["defined"]
            .as_str()
            .or_else(|| node["defined"]["name"].as_str())
        {
            let mut matching = idl.types.iter().filter(|t| t["name"] == name);
            let def = matching
                .next()
                .ok_or_else(|| format!("unknown type {name}"))?;
            if matching.next().is_some() {
                return Err(format!("duplicate type {name}"));
            }
            return check(def.get("type").unwrap_or(def), idl, depth, budget);
        }
        Err("invalid type declaration".into())
    }
    named(fields, false, idl, 0, &mut 4096)
}

/// Encode one non-wrapper instruction. Obtain the trusted schema from a
/// verified registry independently of any request. Deserializing provenance
/// does not authenticate it. Exact replay checks dispatch, argument values,
/// lengths and account requirements before returning bytes.
pub fn encode_checked(
    schema: &ProgramSchema,
    trusted: &ProgramSchema,
    name: &str,
    args: &Value,
    accounts: &[AccountMeta],
) -> Result<Vec<u8>, String> {
    if schema != trusted
        || trusted.provenance != Provenance::Verified
        || trusted
            .deployment
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        || trusted.evidence_refs.is_empty()
        || trusted.evidence_refs.iter().any(|s| s.trim().is_empty())
        || !trusted.unconfirmed_fields.is_empty()
    {
        return Err("verified deployment and evidence required".into());
    }
    let mut matching = trusted.instructions.iter().filter(|ix| ix.name == name);
    let ix = matching.next().ok_or("unknown instruction")?;
    if matching.next().is_some() || ix.prefix.is_empty() || ix.wrapper.is_some() {
        return Err("ambiguous, missing prefix or wrapper instruction".into());
    }
    let fields = ix.args.as_deref().ok_or("unknown argument layout")?;
    let codec = trusted.codec();
    validate_fields(&codec, fields)?;
    let mut bytes = ix.prefix.clone();
    for field in fields {
        let key = field["name"].as_str().ok_or("missing argument name")?;
        let value = args
            .get(key)
            .ok_or_else(|| format!("missing argument {key}"))?;
        if trusted.format == SchemaFormat::Native {
            encode_value_native(&mut bytes, &field["type"], value, key)
        } else {
            encode_value(&codec, &mut bytes, &field["type"], value, key)
        }
        .map_err(|e| e.to_string())?;
    }
    let result = replay_candidate(trusted, accounts, &bytes);
    if result.status != SchemaStatus::Decoded
        || result.name.as_deref() != Some(name)
        || result.args.as_ref() != Some(args)
    {
        return Err(format!(
            "encoding failed exact replay: {:?}",
            result.reasons
        ));
    }
    Ok(bytes)
}
