//! Decode resolved Solana instructions with caller-supplied IDLs.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Idl, IdlInstruction, walker::decode_args};

/// One resolved transaction account. The message determines these privileges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMeta {
    pub pubkey: String,
    pub is_signer: bool,
    pub is_writable: bool,
}

/// The account slot declared by the IDL. Transaction privileges can differ.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AccountRole {
    pub name: String,
    pub signer: bool,
    pub writable: bool,
}

impl IdlInstruction {
    /// Account groups occupy consecutive slots in declaration order.
    pub fn account_roles(&self) -> Vec<AccountRole> {
        fn flatten(accounts: &Value, roles: &mut Vec<AccountRole>) {
            for account in accounts.as_array().into_iter().flatten() {
                if let Some(group) = account.get("accounts") {
                    flatten(group, roles);
                    continue;
                }
                let flag = |modern: &str, legacy: &str| {
                    account
                        .get(modern)
                        .or_else(|| account.get(legacy))
                        .and_then(Value::as_bool)
                        .unwrap_or_default()
                };
                roles.push(AccountRole {
                    name: account["name"].as_str().unwrap_or_default().into(),
                    signer: flag("signer", "isSigner"),
                    writable: flag("writable", "isMut"),
                });
            }
        }
        let mut roles = Vec::new();
        flatten(&self.accounts, &mut roles);
        roles
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DecodedAccount {
    #[serde(flatten)]
    pub meta: AccountMeta,
    /// Absent for remaining accounts and unknown instructions.
    pub role: Option<AccountRole>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DecodeStatus {
    Decoded,
    Undecoded,
}

/// One instruction, including its original bytes even when decoding fails.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DecodedInstruction {
    pub program_id: String,
    pub accounts: Vec<DecodedAccount>,
    pub data: Vec<u8>,
    /// Describes this layer only. Inspect the inner status separately.
    pub status: DecodeStatus,
    /// A recognized prefix keeps its name even if the body is malformed.
    pub name: Option<String>,
    /// Named Borsh arguments, present only for a complete decode.
    pub args: Option<Value>,
    pub inner: Option<Box<DecodedInstruction>>,
}

/// The bytes after the outer discriminator and its declared Borsh arguments
/// are a complete instruction for another program. With no arguments and an
/// eight-byte discriminator the inner instruction starts at byte eight.
/// At most eight wrappers are opened. The next layer retains its raw bytes.
#[derive(Clone, Copy, Debug)]
pub struct Wrapper<'a> {
    pub program_id: &'a str,
    pub instruction: &'a str,
    pub inner_program_id: &'a str,
    /// Index of the first forwarded account in the outer instruction.
    pub account_offset: usize,
}

/// Immutable inputs for decoding any number of instructions. Bind legacy
/// IDLs without an address via [`Idl::address`] or a `{program_id, idl}`
/// JSON envelope. Use `&[]` for programs without wrappers.
#[derive(Clone, Copy, Debug, Default)]
pub struct Decoder<'a> {
    pub idls: &'a [Idl],
    pub wrappers: &'a [Wrapper<'a>],
}

impl Decoder<'_> {
    /// Select the longest nonempty prefix for this program across all IDLs.
    /// Unknown programs, ambiguous prefixes and malformed bodies keep their
    /// data with [`DecodeStatus::Undecoded`]. No shorter prefix is retried.
    pub fn decode_instruction(
        &self,
        program_id: &str,
        accounts: &[AccountMeta],
        data: &[u8],
    ) -> DecodedInstruction {
        self.decode(program_id, accounts, data, 0)
    }

    fn decode(
        &self,
        program_id: &str,
        accounts: &[AccountMeta],
        data: &[u8],
        depth: usize,
    ) -> DecodedInstruction {
        let mut result = DecodedInstruction {
            program_id: program_id.into(),
            accounts: accounts
                .iter()
                .cloned()
                .map(|meta| DecodedAccount { meta, role: None })
                .collect(),
            data: data.to_vec(),
            status: DecodeStatus::Undecoded,
            name: None,
            args: None,
            inner: None,
        };
        let mut longest = 0;
        let mut matched = None;
        for idl in self
            .idls
            .iter()
            .filter(|idl| idl.address.as_deref() == Some(program_id))
        {
            for ix in &idl.instructions {
                let Some(prefix) = ix.prefix(idl.framework) else {
                    continue;
                };
                if !prefix.is_empty() && prefix.len() >= longest && data.starts_with(&prefix) {
                    matched = (prefix.len() > longest).then_some((idl, ix));
                    longest = prefix.len();
                }
            }
        }
        let Some((idl, ix)) = matched else {
            return result;
        };
        result.name = Some(ix.name.clone());
        for (account, role) in result.accounts.iter_mut().zip(ix.account_roles()) {
            account.role = Some(role);
        }
        let fields = match &ix.args {
            Value::Array(fields) => fields.as_slice(),
            Value::Null => &[],
            _ => return result,
        };
        let Ok((args, remaining)) = decode_args(idl, fields, &data[longest..]) else {
            return result;
        };
        if let Some(wrapper) = self
            .wrappers
            .iter()
            .find(|w| w.program_id == program_id && w.instruction == ix.name)
        {
            // Bound stack use and repeated copies even for self-wrapping IDLs.
            if depth >= 8 || remaining.is_empty() {
                return result;
            }
            result.inner = Some(Box::new(self.decode(
                wrapper.inner_program_id,
                accounts.get(wrapper.account_offset..).unwrap_or_default(),
                remaining,
                depth + 1,
            )));
        } else if !remaining.is_empty() {
            return result;
        }
        result.args = Some(args);
        result.status = DecodeStatus::Decoded;
        result
    }
}
