//! Anchor and Shank IDL types.
//!
//! Parses modern Anchor (≥ 0.30, top-level `address` + nested
//! `metadata.{name,version,spec}` + explicit per-ix `discriminator` arrays),
//! legacy Anchor (< 0.30, implicit discriminators) and Shank (integer
//! discriminants) into one canonical [`Idl`] shape. Fields we don't model
//! strongly (instruction `accounts` + `args`, account `type` definitions,
//! errors) are kept as `serde_json::Value` so downstream consumers that need
//! them aren't blocked on us strongly typing the entire IDL grammar.
//!
//! Discriminator semantics live in [`crate::discriminator`]; this module only
//! parses + carries values.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::IdlError;
use crate::discriminator::{compute_account_discriminator, compute_legacy_ix_discriminator};

/// Which IDL grammar produced this entry. The enum is `non_exhaustive` so
/// adding more variants later is non-breaking.
///
/// - `Anchor` uses explicit prefixes or a hash of the Rust method name.
/// - `Native` programs can declare variable-width instruction tags.
/// - `Shank` declares a typed integer discriminant.
/// - `Codama` instructions require explicit discriminator bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Framework {
    Anchor,
    Native,
    Shank,
    Codama,
}

impl Framework {
    /// Stable storage / filter label for a framework variant.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anchor => "anchor",
            Self::Native => "native",
            Self::Shank => "shank",
            Self::Codama => "codama",
        }
    }
}

/// Canonical, in-process IDL representation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Idl {
    /// On-chain program id, if the IDL declares one. Modern Anchor IDLs put
    /// this at the top level; legacy IDLs omit it.
    pub address: Option<String>,
    pub name: String,
    pub version: String,
    /// Modern Anchor IDLs carry a `metadata.spec` string (e.g. `"0.1.0"`)
    /// declaring which IDL grammar they conform to. Legacy IDLs lack it.
    pub spec: Option<String>,
    /// Optional free-text description from `metadata.description` —
    /// standard Anchor metadata. On-chain IDLs sometimes carry this.
    pub description: Option<String>,
    pub framework: Framework,
    pub instructions: Vec<IdlInstruction>,
    pub accounts: Vec<IdlAccountDef>,
    pub types: Vec<Value>,
    pub errors: Vec<Value>,
}

/// One instruction entry. `discriminator` holds an explicit prefix of any
/// nonzero length, including a Shank integer converted to little-endian bytes.
/// [`Idl::instruction_discriminator`] also handles implicit Anchor prefixes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdlInstruction {
    pub name: String,
    pub discriminator: Option<Vec<u8>>,
    /// Variable-width dispatch prefix for native programs (for example the
    /// System Program's four-byte little-endian instruction tag). Anchor,
    /// Shank, and Codama instructions leave this unset.
    pub native_discriminator: Option<Vec<u8>>,
    pub accounts: Value,
    pub args: Value,
}

/// One account-type entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdlAccountDef {
    pub name: String,
    pub discriminator: Option<[u8; 8]>,
    /// Raw `type` field — usually `{ kind: "struct", fields: [...] }`.
    pub r#type: Value,
}

impl IdlAccountDef {
    pub fn discriminator_bytes(&self) -> [u8; 8] {
        self.discriminator
            .unwrap_or_else(|| compute_account_discriminator(&self.name))
    }
}

impl Idl {
    /// Parse an Anchor or Shank IDL JSON document (bytes).
    pub fn from_json_slice(bytes: &[u8]) -> Result<Self, IdlError> {
        let value: Value = serde_json::from_slice(bytes).map_err(IdlError::Json)?;
        Self::from_value(value)
    }

    /// Parse an Anchor or Shank IDL JSON document already decoded into a `Value`.
    pub fn from_value(value: Value) -> Result<Self, IdlError> {
        if let Some(wrapper) = value.as_object()
            && let (Some(program_id), Some(inner)) = (wrapper.get("program_id"), wrapper.get("idl"))
        {
            let program_id = program_id
                .as_str()
                .ok_or(IdlError::MissingField("program_id"))?;
            let mut idl = Self::from_value(inner.clone())?;
            idl.address = Some(program_id.to_string());
            return Ok(idl);
        }

        let wire: IdlOnWire = serde_json::from_value(value).map_err(IdlError::Json)?;
        let metadata_address = wire
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.address.clone());
        let metadata_framework = wire
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.origin.as_deref())
            .and_then(framework_from_origin);

        let (name, version, spec, description) = match wire.metadata {
            Some(meta) => {
                let name = meta
                    .name
                    .or(wire.name)
                    .ok_or(IdlError::MissingField("name"))?;
                let version = meta
                    .version
                    .or(wire.version)
                    .ok_or(IdlError::MissingField("version"))?;
                (name, version, meta.spec, meta.description)
            }
            None => {
                let name = wire.name.ok_or(IdlError::MissingField("name"))?;
                let version = wire.version.ok_or(IdlError::MissingField("version"))?;
                (name, version, None, None)
            }
        };

        let framework = wire.framework.or(metadata_framework).unwrap_or_else(|| {
            if wire.instructions.iter().any(|ix| ix.discriminant.is_some()) {
                Framework::Shank
            } else {
                Framework::Anchor
            }
        });
        let instructions = wire
            .instructions
            .into_iter()
            .map(IdlInstruction::from_wire)
            .collect::<Result<Vec<_>, _>>()?;
        let accounts = wire
            .accounts
            .into_iter()
            .map(IdlAccountDef::from_wire)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Idl {
            address: wire.address.or(metadata_address),
            name,
            version,
            spec,
            description,
            framework,
            instructions,
            accounts,
            types: wire.types,
            errors: wire.errors,
        })
    }

    /// Effective dispatch prefix for an instruction by name.
    ///
    /// Legacy Anchor hashes to eight bytes. Explicit prefixes can be any length.
    /// Non-Anchor IDLs without explicit dispatch bytes return `None`.
    pub fn instruction_discriminator(&self, name: &str) -> Option<Vec<u8>> {
        let instruction = self.instructions.iter().find(|ix| ix.name == name)?;
        instruction.prefix(self.framework).map(|p| p.into_owned())
    }

    /// Effective 8-byte discriminator for an account type by name. `None` if
    /// no such account is declared.
    pub fn account_discriminator(&self, name: &str) -> Option<[u8; 8]> {
        self.accounts
            .iter()
            .find(|a| a.name == name)
            .map(IdlAccountDef::discriminator_bytes)
    }
}

// ---------------------------------------------------------------------------
// Wire-shape helpers (private)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct IdlOnWire {
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    metadata: Option<IdlMetadataWire>,
    // Legacy top-level fields. Used iff `metadata` is missing.
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
    /// Optional top-level framework override. When absent, defaults to
    /// `Anchor` (the historical assumption). Native-program registry
    /// entries set this to `"native"`.
    #[serde(default)]
    framework: Option<Framework>,
    #[serde(default)]
    instructions: Vec<IdlInstructionWire>,
    #[serde(default)]
    accounts: Vec<IdlAccountDefWire>,
    #[serde(default)]
    types: Vec<Value>,
    #[serde(default)]
    errors: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct IdlMetadataWire {
    /// Some legacy generated IDLs put the deployed program id under
    /// `metadata.address` rather than at the document root.
    #[serde(default)]
    address: Option<String>,
    /// Generator family used by legacy IDLs (`anchor`, `shank`, ...).
    #[serde(default)]
    origin: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    spec: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

fn framework_from_origin(origin: &str) -> Option<Framework> {
    match origin.trim().to_ascii_lowercase().as_str() {
        "anchor" => Some(Framework::Anchor),
        "shank" => Some(Framework::Shank),
        "codama" => Some(Framework::Codama),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
struct IdlInstructionWire {
    name: String,
    #[serde(default)]
    discriminator: Option<Vec<u8>>,
    #[serde(default)]
    native_discriminator: Option<Vec<u8>>,
    #[serde(default)]
    discriminant: Option<Discriminant>,
    #[serde(default)]
    accounts: Value,
    #[serde(default)]
    args: Value,
}

#[derive(Debug, Deserialize)]
struct IdlAccountDefWire {
    name: String,
    #[serde(default)]
    discriminator: Option<Vec<u8>>,
    #[serde(default, rename = "type")]
    r#type: Value,
}

/// Shank encodes a typed integer tag in little-endian order.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "lowercase")]
enum Discriminant {
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
}

impl Discriminant {
    fn bytes(self) -> Vec<u8> {
        match self {
            Self::U8(n) => vec![n],
            Self::U16(n) => n.to_le_bytes().to_vec(),
            Self::U32(n) => n.to_le_bytes().to_vec(),
            Self::U64(n) => n.to_le_bytes().to_vec(),
        }
    }
}

impl IdlInstruction {
    pub(crate) fn prefix(&self, framework: Framework) -> Option<std::borrow::Cow<'_, [u8]>> {
        let explicit = match framework {
            Framework::Native => self
                .native_discriminator
                .as_ref()
                .or(self.discriminator.as_ref()),
            _ => self.discriminator.as_ref(),
        };
        explicit.map(|v| v.as_slice().into()).or_else(|| {
            (framework == Framework::Anchor)
                .then(|| compute_legacy_ix_discriminator(&self.name).to_vec().into())
        })
    }

    fn from_wire(w: IdlInstructionWire) -> Result<Self, IdlError> {
        if w.native_discriminator.as_ref().is_some_and(Vec::is_empty) {
            return Err(IdlError::BadDiscriminator { len: 0 });
        }
        Ok(IdlInstruction {
            name: w.name,
            discriminator: match w.discriminator {
                Some(bytes) if bytes.is_empty() => {
                    return Err(IdlError::BadDiscriminator { len: 0 });
                }
                declared => declared.or_else(|| w.discriminant.map(Discriminant::bytes)),
            },
            native_discriminator: w.native_discriminator,
            accounts: w.accounts,
            args: w.args,
        })
    }
}

impl IdlAccountDef {
    fn from_wire(w: IdlAccountDefWire) -> Result<Self, IdlError> {
        Ok(IdlAccountDef {
            name: w.name,
            discriminator: w.discriminator.map(parse_disc).transpose()?,
            r#type: w.r#type,
        })
    }
}

fn parse_disc(bytes: Vec<u8>) -> Result<[u8; 8], IdlError> {
    <[u8; 8]>::try_from(bytes.as_slice())
        .map_err(|_| IdlError::BadDiscriminator { len: bytes.len() })
}

/// Extract the referenced type name from `{ "defined": "Foo" }` or
/// `{ "defined": { "name": "Foo" } }`.
pub(crate) fn defined_name(node: &Value) -> Option<&str> {
    let def = node.get("defined")?;
    def.as_str()
        .or_else(|| def.get("name").and_then(Value::as_str))
}

/// Anchor tuple variants list type nodes directly instead of named fields.
pub(crate) fn tuple_fields(fields: &[Value]) -> bool {
    fields.first().is_some_and(|f| f.get("name").is_none())
}

pub(crate) fn supported_layout(node: &Value) -> bool {
    node.get("serialization").is_none_or(|s| s == "borsh") && node["repr"]["kind"] != "c"
}

/// Look up a named type definition in an IDL/schema `types[]` slice.
pub(crate) fn lookup_type<'a>(types: &'a [Value], name: &str) -> Option<&'a Value> {
    types.iter().find_map(|t| {
        let t_name = t.get("name").and_then(Value::as_str)?;
        if t_name == name && supported_layout(t) {
            // Modern Anchor nests under `t.type`; legacy IDLs sometimes flatten it.
            t.get("type").or(Some(t))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_modern_anchor_shape() {
        let raw = json!({
            "address": "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4",
            "metadata": { "name": "jupiter", "version": "0.1.0", "spec": "0.1.0" },
            "instructions": [
                {
                    "name": "route",
                    "discriminator": [10, 20, 30, 40, 50, 60, 70, 80],
                    "accounts": [],
                    "args": []
                }
            ],
            "accounts": [
                { "name": "TokenLedger", "discriminator": [1, 2, 3, 4, 5, 6, 7, 8] }
            ]
        });

        let idl = Idl::from_value(raw).expect("parses");
        assert_eq!(
            idl.address.as_deref(),
            Some("JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4")
        );
        assert_eq!(idl.name, "jupiter");
        assert_eq!(idl.version, "0.1.0");
        assert_eq!(idl.spec.as_deref(), Some("0.1.0"));
        assert_eq!(idl.framework, Framework::Anchor);
        assert_eq!(idl.instructions.len(), 1);
        // The explicit IDL value wins over the computed fallback.
        assert_eq!(
            idl.instruction_discriminator("route"),
            Some(vec![10, 20, 30, 40, 50, 60, 70, 80])
        );
        assert_eq!(
            idl.account_discriminator("TokenLedger"),
            Some([1, 2, 3, 4, 5, 6, 7, 8])
        );
    }

    #[test]
    fn parses_legacy_anchor_shape_top_level_name_version() {
        let raw = json!({
            "version": "0.29.0",
            "name": "my_program",
            "instructions": [
                { "name": "initialize", "accounts": [], "args": [] }
            ],
            "accounts": [
                { "name": "User", "type": { "kind": "struct", "fields": [] } }
            ]
        });

        let idl = Idl::from_value(raw).expect("parses");
        assert!(idl.address.is_none());
        assert_eq!(idl.name, "my_program");
        assert_eq!(idl.version, "0.29.0");
        assert!(idl.spec.is_none());

        // No explicit discriminator → must compute from name.
        let disc = idl
            .instruction_discriminator("initialize")
            .expect("known method");
        // sha256("global:initialize")[0..8] — pinned Anchor reference value.
        assert_eq!(disc, vec![175, 175, 109, 31, 13, 152, 155, 237]);

        let acct = idl.account_discriminator("User").expect("known account");
        // sha256("account:User")[0..8]
        assert_eq!(acct, [159, 117, 95, 227, 239, 151, 58, 236]);
    }

    #[test]
    fn wrapper_supplies_an_omitted_program_address() {
        let raw = json!({
            "program_id": "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD",
            "idl": {
                "version": "1.13.0",
                "name": "kamino_lending",
                "instructions": [],
                "accounts": [],
                "types": [],
                "errors": []
            }
        });

        let idl = Idl::from_value(raw).expect("parses");
        assert_eq!(
            idl.address.as_deref(),
            Some("KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD")
        );
        assert_eq!(idl.name, "kamino_lending");
        assert_eq!(idl.framework, Framework::Anchor);
    }

    #[test]
    fn legacy_camel_case_instruction_hashes_the_rust_name() {
        let raw = json!({
            "version": "0.29.0",
            "name": "legacy_program",
            "instructions": [
                { "name": "initializeUserStats", "accounts": [], "args": [] }
            ]
        });

        let idl = Idl::from_value(raw).expect("parses");
        // sha256("global:initialize_user_stats")[0..8], not the hash of the
        // camelCase spelling ([5, 164, 157, 197, 147, 220, 229, 243]).
        assert_eq!(
            idl.instruction_discriminator("initializeUserStats"),
            Some(vec![254, 243, 72, 98, 251, 130, 168, 213])
        );
    }

    #[test]
    fn explicit_camel_case_discriminator_still_wins() {
        let explicit = [9, 8, 7, 6, 5, 4, 3, 2];
        let raw = json!({
            "address": "11111111111111111111111111111111",
            "metadata": { "name": "modern", "version": "1.0.0", "spec": "0.1.0" },
            "instructions": [
                {
                    "name": "initializeUserStats",
                    "discriminator": explicit,
                    "accounts": [],
                    "args": []
                }
            ]
        });

        let idl = Idl::from_value(raw).expect("parses");
        assert_eq!(
            idl.instruction_discriminator("initializeUserStats"),
            Some(explicit.to_vec())
        );
    }

    #[test]
    fn legacy_metadata_supplies_address_and_framework() {
        let raw = json!({
            "version": "0.2.4",
            "name": "phoenix_v1",
            "metadata": {
                "origin": "shank",
                "address": "PhoeNiXZ8ByJGLkxNfZRnkUfjvmuYqLR89jjFHGqdXY"
            },
            "instructions": [
                { "name": "Swap", "accounts": [], "args": [] }
            ]
        });

        let idl = Idl::from_value(raw).expect("parses");
        assert_eq!(
            idl.address.as_deref(),
            Some("PhoeNiXZ8ByJGLkxNfZRnkUfjvmuYqLR89jjFHGqdXY")
        );
        assert_eq!(idl.framework, Framework::Shank);
        assert_eq!(
            idl.instruction_discriminator("Swap"),
            None,
            "a Shank instruction must not inherit Anchor hashing"
        );
    }

    #[test]
    fn missing_name_returns_typed_error() {
        let raw = json!({ "version": "0.1.0", "instructions": [], "accounts": [] });
        let err = Idl::from_value(raw).unwrap_err();
        assert!(matches!(err, IdlError::MissingField("name")));
    }

    #[test]
    fn missing_version_returns_typed_error() {
        let raw = json!({ "name": "x", "instructions": [], "accounts": [] });
        let err = Idl::from_value(raw).unwrap_err();
        assert!(matches!(err, IdlError::MissingField("version")));
    }

    /// An instruction keeps a declared discriminator of any length (a
    /// standard IDL's one-byte tag); an account's is Anchor's eight bytes.
    #[test]
    fn bad_discriminator_length_returns_typed_error() {
        let idl = |instruction: Value, account: Value| {
            Idl::from_value(json!({
                "name": "x",
                "version": "0.1.0",
                "framework": "codama",
                "instructions": [
                    { "name": "foo", "discriminator": instruction, "accounts": [], "args": [] }
                ],
                "accounts": [{ "name": "A", "discriminator": account }]
            }))
        };
        let eight = json!([1, 2, 3, 4, 5, 6, 7, 8]);
        let short = idl(json!([3]), eight.clone()).unwrap();
        assert_eq!(short.instruction_discriminator("foo"), Some(vec![3]));
        let err = idl(json!([]), eight).unwrap_err();
        assert!(matches!(err, IdlError::BadDiscriminator { len: 0 }));
        let err = idl(json!([3]), json!([1, 2, 3])).unwrap_err();
        assert!(matches!(err, IdlError::BadDiscriminator { len: 3 }));
    }

    #[test]
    fn malformed_json_returns_typed_error() {
        let err = Idl::from_json_slice(b"not json").unwrap_err();
        assert!(matches!(err, IdlError::Json(_)));
    }

    #[test]
    fn framework_parses_from_explicit_field_and_defaults_to_anchor() {
        for (framework, expected) in [
            (None, Framework::Anchor),
            (Some("anchor"), Framework::Anchor),
            (Some("native"), Framework::Native),
            (Some("shank"), Framework::Shank),
            (Some("codama"), Framework::Codama),
        ] {
            let mut raw = json!({ "name": "x", "version": "0.1.0" });
            if let Some(framework) = framework {
                raw["framework"] = json!(framework);
            }
            let idl = Idl::from_value(raw).expect("parses");
            assert_eq!(idl.framework, expected, "{framework:?}");
        }
    }

    #[test]
    fn description_surfaced_from_metadata() {
        let raw = json!({
            "name": "x",
            "version": "0.1.0",
            "metadata": { "name": "x", "version": "0.1.0", "description": "a thing" }
        });
        let idl = Idl::from_value(raw).expect("parses");
        assert_eq!(idl.description.as_deref(), Some("a thing"));
    }
}
