//! Solana transactions for native hosts and guests. [`Transaction::decode`]
//! and [`Message::wire_instructions`] split legacy, v0 and v1 messages with
//! caller-supplied tables and no I/O. Guests may use [`Message::resolve`]
//! to fetch v0 tables. A v1
//! message has no tables; its compute budget rides in [`TransactionConfig`],
//! which resolving turns back into compute budget instructions. Every length and index is checked; a
//! malformed transaction is `svm_tx_invalid`, a bad lookup table
//! `svm_table_invalid`. An [`Instruction`] serializes in the shape
//! `svm_stage_ix` takes (`program_id`, `accounts`, `data_base64`).

use std::fmt;
use std::str::FromStr;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::chain::Svm;
use crate::{Error, Result, err};

/// IDL parsing and instruction decoding (feature `svm-idl`).
#[cfg(feature = "svm-idl")]
pub use aomi_idl as idl;

/// The most bytes a legacy or v0 transaction may have: one packet.
const PACKET_SIZE: usize = 1232;
/// The first byte of a v1 transaction: the version prefix, not a signature count.
const V1_PREFIX: u8 = 0x81;
/// The most bytes a v1 transaction may have.
const V1_MAX_SIZE: usize = 4096;
/// v1 caps on signers, static keys and instructions.
const V1_MAX_SIGNATURES: u8 = 12;
const V1_MAX_KEYS: u8 = 64;
const V1_MAX_INSTRUCTIONS: u8 = 64;
/// v1 config mask bits; the priority fee takes both of the low two.
const V1_PRIORITY_FEE: u32 = 0b11;
const V1_COMPUTE_UNIT_LIMIT: u32 = 0b100;
const V1_LOADED_ACCOUNTS_DATA_SIZE: u32 = 0b1000;
const V1_HEAP_SIZE: u32 = 0b1_0000;
/// A v1 heap size is a multiple of 1 KiB within these bounds.
const V1_HEAP_RANGE: std::ops::RangeInclusive<u32> = 32 * 1024..=256 * 1024;
/// The compute budget program, whose instructions a v1 config stands for.
const COMPUTE_BUDGET_PROGRAM: &str = "ComputeBudget111111111111111111111111111111";
/// The address lookup table program, which owns every table account.
const TABLE_PROGRAM: &str = "AddressLookupTab1e1111111111111111111111111";
/// Bytes of a table account before its addresses.
const TABLE_META_SIZE: usize = 56;
/// The table account discriminator of an initialized table.
const TABLE_INITIALIZED: u32 = 1;

/// A 32-byte account address, base58 as text.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pubkey(pub [u8; 32]);

impl FromStr for Pubkey {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        let mut key = [0; 32];
        match bs58::decode(s).onto(&mut key) {
            Ok(32) => Ok(Self(key)),
            _ => Err(err(
                "svm_pubkey_invalid",
                format!("`{s}` is not a 32-byte address"),
            )),
        }
    }
}

impl fmt::Display for Pubkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&bs58::encode(self.0).into_string())
    }
}

impl fmt::Debug for Pubkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Serialize for Pubkey {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// A transaction as a venue returns it: its signatures and its message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transaction {
    /// One per required signer; all zero while unsigned.
    pub signatures: Vec<[u8; 64]>,
    pub message: Message,
}

impl Transaction {
    pub fn from_base64(text: &str) -> Result<Self> {
        let bytes = STANDARD
            .decode(text.trim())
            .map_err(|e| invalid(format!("base64: {e}")))?;
        Self::decode(&bytes)
    }

    /// Decodes the wire bytes; trailing bytes and a signature count other
    /// than the header's are refused. Legacy and v0 put a compact signature
    /// count first and the message after the signatures; v1 starts with its
    /// version byte and puts exactly the header's signatures after the message.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let first = *bytes.first().ok_or_else(|| invalid("no bytes"))?;
        let limit = if first == V1_PREFIX {
            V1_MAX_SIZE
        } else {
            PACKET_SIZE
        };
        if bytes.len() > limit {
            return Err(invalid(format!("{} bytes, more than {limit}", bytes.len())));
        }
        let mut r = Reader { bytes, at: 0 };
        let (signatures, message) = match first {
            V1_PREFIX => {
                r.byte()?;
                let message = Message::read_v1(&mut r)?;
                let signatures = (0..message.header.required_signatures)
                    .map(|_| r.array())
                    .collect::<Result<Vec<[u8; 64]>>>()?;
                (signatures, message)
            }
            b if b & 0x80 != 0 => {
                return Err(invalid(format!("transaction version {}", b & 0x7f)));
            }
            _ => {
                let count = r.len()?;
                let signatures = (0..count)
                    .map(|_| r.array())
                    .collect::<Result<Vec<[u8; 64]>>>()?;
                let message = Message::read(&mut r)?;
                if signatures.len() != usize::from(message.header.required_signatures) {
                    return Err(invalid(format!(
                        "{} signatures for {} required signers",
                        signatures.len(),
                        message.header.required_signatures
                    )));
                }
                (signatures, message)
            }
        };
        r.end()?;
        Ok(Self {
            signatures,
            message,
        })
    }

    /// True when no signature is filled in.
    pub fn is_unsigned(&self) -> bool {
        self.signatures.iter().all(|s| s.iter().all(|b| *b == 0))
    }
}

/// The message version; serializes as `svm_stage_ix` takes it: `"legacy"`,
/// `"v0"` or `"v1"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Version {
    Legacy,
    V0,
    V1,
}

/// A v1 message's compute budget, set in the message instead of by compute
/// budget instructions. Empty for legacy and v0, whose budget is in their
/// instructions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransactionConfig {
    /// Lamports paid on top of the base fee.
    pub priority_fee: Option<u64>,
    pub compute_unit_limit: Option<u32>,
    pub loaded_accounts_data_size_limit: Option<u32>,
    /// Bytes; a multiple of 1 KiB from 32 KiB to 256 KiB.
    pub heap_size: Option<u32>,
}

impl TransactionConfig {
    /// The config as compute budget instructions: unit limit, unit price,
    /// heap frame, loaded data size. Staged as v1 with the rest, they let the
    /// host rebuild the same config, so a venue's budget is never dropped.
    /// Stage them as v1 only: in v0 they would shift every instruction's
    /// position. The price is the fee spread over the limit, rounded up, so
    /// the rebuilt fee can be up to `limit / 1_000_000 + 1` lamports more.
    /// With no limit there is nothing to price, and the fee is left out.
    pub fn budget(&self) -> Vec<Instruction> {
        let program_id = compute_budget_program();
        let ix = |tag: u8, value: &[u8]| Instruction {
            program_id,
            accounts: Vec::new(),
            data: [&[tag][..], value].concat(),
        };
        let price = self
            .priority_fee
            .zip(self.compute_unit_limit)
            .filter(|(fee, limit)| *fee > 0 && *limit > 0)
            .map(|(fee, limit)| {
                let price = (u128::from(fee) * 1_000_000).div_ceil(u128::from(limit));
                u64::try_from(price).unwrap_or(u64::MAX)
            });
        [
            self.compute_unit_limit.map(|v| ix(2, &v.to_le_bytes())),
            price.map(|v| ix(3, &v.to_le_bytes())),
            self.heap_size.map(|v| ix(1, &v.to_le_bytes())),
            self.loaded_accounts_data_size_limit
                .map(|v| ix(4, &v.to_le_bytes())),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Signers, the fee payer first; the first keys of the message.
    pub required_signatures: u8,
    /// The last this many signers are read-only.
    pub readonly_signed: u8,
    /// The last this many static keys are read-only.
    pub readonly_unsigned: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub version: Version,
    pub header: Header,
    /// The static account keys, signers first.
    pub keys: Vec<Pubkey>,
    pub blockhash: [u8; 32],
    pub instructions: Vec<CompiledInstruction>,
    /// v0 only: the tables whose entries extend the account list.
    pub lookups: Vec<Lookup>,
    /// v1 only: the compute budget.
    pub config: TransactionConfig,
}

/// An instruction by account index: static keys, then every table's writable
/// entries, then every table's read-only entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledInstruction {
    pub program: u8,
    pub accounts: Vec<u8>,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lookup {
    pub table: Pubkey,
    pub writable: Vec<u8>,
    pub readonly: Vec<u8>,
}

impl Message {
    /// Reads a legacy or v0 message; v1 has its own envelope and `read_v1`.
    fn read(r: &mut Reader) -> Result<Self> {
        let first = r.byte()?;
        let v0 = match first {
            0x80 => true,
            b if b & 0x80 != 0 => {
                return Err(invalid(format!("message version {}", b & 0x7f)));
            }
            _ => false,
        };
        let required_signatures = if v0 { r.byte()? } else { first };
        let header = Header {
            required_signatures,
            readonly_signed: r.byte()?,
            readonly_unsigned: r.byte()?,
        };
        let count = r.len()?;
        let keys = (0..count)
            .map(|_| r.array().map(Pubkey))
            .collect::<Result<Vec<_>>>()?;
        let blockhash = r.array()?;
        let count = r.len()?;
        let instructions = (0..count)
            .map(|_| {
                Ok(CompiledInstruction {
                    program: r.byte()?,
                    accounts: r.vec()?,
                    data: r.vec()?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let lookups = if v0 {
            let count = r.len()?;
            (0..count)
                .map(|_| {
                    Ok(Lookup {
                        table: Pubkey(r.array()?),
                        writable: r.vec()?,
                        readonly: r.vec()?,
                    })
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        let message = Self {
            version: if v0 { Version::V0 } else { Version::Legacy },
            header,
            keys,
            blockhash,
            instructions,
            lookups,
            config: TransactionConfig::default(),
        };
        message.check()?;
        Ok(message)
    }

    /// Reads a v1 message after its version byte: header, config mask,
    /// blockhash, u8 instruction and key counts, keys, the config values the
    /// mask names, every instruction's 4-byte header, then their payloads.
    fn read_v1(r: &mut Reader) -> Result<Self> {
        let header = Header {
            required_signatures: r.byte()?,
            readonly_signed: r.byte()?,
            readonly_unsigned: r.byte()?,
        };
        let mask = u32::from_le_bytes(r.array()?);
        let known =
            V1_PRIORITY_FEE | V1_COMPUTE_UNIT_LIMIT | V1_LOADED_ACCOUNTS_DATA_SIZE | V1_HEAP_SIZE;
        if mask & !known != 0 || matches!(mask & V1_PRIORITY_FEE, 0b01 | 0b10) {
            return Err(invalid(format!("config mask {mask:#b}")));
        }
        let blockhash = r.array()?;
        let instruction_count = r.byte()?;
        let key_count = r.byte()?;
        if instruction_count > V1_MAX_INSTRUCTIONS || key_count > V1_MAX_KEYS {
            return Err(invalid(format!(
                "{instruction_count} instructions and {key_count} keys, more than v1 allows"
            )));
        }
        let keys = (0..key_count)
            .map(|_| r.array().map(Pubkey))
            .collect::<Result<Vec<_>>>()?;
        let has = |bit: u32| mask & bit == bit;
        let config = TransactionConfig {
            priority_fee: has(V1_PRIORITY_FEE)
                .then(|| r.array().map(u64::from_le_bytes))
                .transpose()?,
            compute_unit_limit: has(V1_COMPUTE_UNIT_LIMIT)
                .then(|| r.array().map(u32::from_le_bytes))
                .transpose()?,
            loaded_accounts_data_size_limit: has(V1_LOADED_ACCOUNTS_DATA_SIZE)
                .then(|| r.array().map(u32::from_le_bytes))
                .transpose()?,
            heap_size: has(V1_HEAP_SIZE)
                .then(|| r.array().map(u32::from_le_bytes))
                .transpose()?,
        };
        let heads = (0..instruction_count)
            .map(|_| Ok((r.byte()?, r.byte()?, u16::from_le_bytes(r.array()?))))
            .collect::<Result<Vec<_>>>()?;
        let instructions = heads
            .into_iter()
            .map(|(program, accounts, data)| {
                Ok(CompiledInstruction {
                    program,
                    accounts: r.take(usize::from(accounts))?.to_vec(),
                    data: r.take(usize::from(data))?.to_vec(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let message = Self {
            version: Version::V1,
            header,
            keys,
            blockhash,
            instructions,
            lookups: Vec::new(),
            config,
        };
        message.check()?;
        message.check_v1()?;
        Ok(message)
    }

    fn check(&self) -> Result<()> {
        let h = self.header;
        if h.required_signatures == 0 || h.readonly_signed >= h.required_signatures {
            return Err(invalid("the fee payer must be a writable signer"));
        }
        if usize::from(h.required_signatures) + usize::from(h.readonly_unsigned) > self.keys.len() {
            return Err(invalid("the header counts more keys than the message has"));
        }
        let loaded: usize = self
            .lookups
            .iter()
            .map(|l| l.writable.len() + l.readonly.len())
            .sum();
        if self.keys.len() + loaded > 256 {
            return Err(invalid("more than 256 accounts"));
        }
        Ok(())
    }

    /// The rules a v1 message adds, checked as the runtime checks them.
    fn check_v1(&self) -> Result<()> {
        if self.header.required_signatures > V1_MAX_SIGNATURES {
            return Err(invalid(format!(
                "{} signers, more than {V1_MAX_SIGNATURES}",
                self.header.required_signatures
            )));
        }
        let mut sorted = self.keys.clone();
        sorted.sort_unstable();
        if sorted.windows(2).any(|w| w[0] == w[1]) {
            return Err(invalid("a key appears twice"));
        }
        if let Some(heap) = self.config.heap_size
            && (heap % 1024 != 0 || !V1_HEAP_RANGE.contains(&heap))
        {
            return Err(invalid(format!("heap size {heap}")));
        }
        let keys = self.keys.len();
        for ix in &self.instructions {
            if ix.program == 0 {
                return Err(invalid("the fee payer cannot be a program"));
            }
            if let Some(i) = std::iter::once(&ix.program)
                .chain(&ix.accounts)
                .find(|i| usize::from(**i) >= keys)
            {
                return Err(invalid(format!("account index {i} is out of range")));
            }
        }
        Ok(())
    }

    pub fn fee_payer(&self) -> &Pubkey {
        // `check` guarantees at least one signer key.
        &self.keys[0]
    }

    /// The instructions with every account resolved; `tables` are the
    /// message's lookup tables in its own order. A v1 message's config comes
    /// first, as [`TransactionConfig::budget`] instructions.
    pub fn instructions(&self, tables: &[Table]) -> Result<Vec<Instruction>> {
        let body = self.wire_instructions(tables)?;
        // v1 takes its budget from the config only. Body budget instructions
        // are inert, and staging them would override the config.
        let budget = compute_budget_program();
        Ok(self
            .config
            .budget()
            .into_iter()
            .chain(
                body.into_iter()
                    .filter(|ix| self.version != Version::V1 || ix.program_id != budget),
            )
            .collect())
    }

    /// Resolve exactly the instructions present on the wire, in order, using
    /// caller-supplied lookup tables. Leaves v1 config separate and preserves
    /// inert body instructions for inspection. Performs no chain reads.
    pub fn wire_instructions(&self, tables: &[Table]) -> Result<Vec<Instruction>> {
        self.check()?;
        if tables.len() != self.lookups.len()
            || tables
                .iter()
                .zip(&self.lookups)
                .any(|(t, l)| t.key != l.table)
        {
            return Err(err(
                "svm_table_invalid",
                "the tables do not match the message's lookups",
            ));
        }
        let h = self.header;
        let signers = usize::from(h.required_signatures);
        let writable_signers = signers - usize::from(h.readonly_signed);
        let writable_unsigned = self.keys.len() - usize::from(h.readonly_unsigned);
        let mut accounts: Vec<AccountMeta> = self
            .keys
            .iter()
            .enumerate()
            .map(|(i, key)| AccountMeta {
                pubkey: *key,
                is_signer: i < signers,
                is_writable: if i < signers {
                    i < writable_signers
                } else {
                    i < writable_unsigned
                },
            })
            .collect();
        for writable in [true, false] {
            for (table, lookup) in tables.iter().zip(&self.lookups) {
                let indexes = if writable {
                    &lookup.writable
                } else {
                    &lookup.readonly
                };
                for index in indexes {
                    let pubkey = *table.addresses.get(usize::from(*index)).ok_or_else(|| {
                        err(
                            "svm_table_invalid",
                            format!("table {} has no entry {index}", table.key),
                        )
                    })?;
                    accounts.push(AccountMeta {
                        pubkey,
                        is_signer: false,
                        is_writable: writable,
                    });
                }
            }
        }
        let at = |index: u8| {
            accounts
                .get(usize::from(index))
                .copied()
                .ok_or_else(|| invalid(format!("account index {index} is out of range")))
        };
        let resolved = self.instructions.iter().map(|ix| {
            // A program is always a static key, never a table entry.
            let program_id = *self
                .keys
                .get(usize::from(ix.program))
                .ok_or_else(|| invalid(format!("program index {} is not static", ix.program)))?;
            Ok(Instruction {
                program_id,
                accounts: ix.accounts.iter().map(|i| at(*i)).collect::<Result<_>>()?,
                data: ix.data.clone(),
            })
        });
        resolved.collect()
    }

    /// Reads the lookup tables through `svm` and resolves the instructions.
    pub async fn resolve(&self, svm: &Svm) -> Result<Vec<Instruction>> {
        let mut tables = Vec::with_capacity(self.lookups.len());
        for lookup in &self.lookups {
            tables.push(Table::fetch(svm, lookup.table).await?);
        }
        self.instructions(&tables)
    }
}

/// An address lookup table's entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    pub key: Pubkey,
    pub addresses: Vec<Pubkey>,
}

impl Table {
    /// Decodes a table account's data.
    pub fn decode(key: Pubkey, data: &[u8]) -> Result<Self> {
        let bad = |why: String| err("svm_table_invalid", format!("table {key}: {why}"));
        let (meta, entries) = data
            .split_at_checked(TABLE_META_SIZE)
            .ok_or_else(|| bad(format!("{} bytes, shorter than its header", data.len())))?;
        let kind = u32::from_le_bytes([meta[0], meta[1], meta[2], meta[3]]);
        if kind != TABLE_INITIALIZED {
            return Err(bad(format!(
                "account kind {kind}, not an initialized table"
            )));
        }
        let (addresses, rest) = entries.as_chunks::<32>();
        if !rest.is_empty() || addresses.len() > 256 {
            return Err(bad(format!("{} entry bytes", entries.len())));
        }
        Ok(Self {
            key,
            addresses: addresses.iter().map(|a| Pubkey(*a)).collect(),
        })
    }

    /// Reads the table account with `getAccountInfo` and decodes it.
    pub async fn fetch(svm: &Svm, key: Pubkey) -> Result<Self> {
        let bad = |why: &str| err("svm_table_invalid", format!("table {key}: {why}"));
        let reply = svm.account(&key.to_string()).await?;
        let account = reply
            .get("value")
            .filter(|v| !v.is_null())
            .ok_or_else(|| bad("no such account"))?;
        if account.get("owner").and_then(Value::as_str) != Some(TABLE_PROGRAM) {
            return Err(bad("not owned by the lookup table program"));
        }
        let data = account
            .pointer("/data/0")
            .and_then(Value::as_str)
            .and_then(|d| STANDARD.decode(d).ok())
            .ok_or_else(|| bad("account data is not base64"))?;
        Self::decode(key, &data)
    }
}

/// An instruction with its accounts resolved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Instruction {
    pub program_id: Pubkey,
    pub accounts: Vec<AccountMeta>,
    #[serde(rename = "data_base64", serialize_with = "base64")]
    pub data: Vec<u8>,
}

#[cfg(feature = "svm-idl")]
impl Instruction {
    /// Decode this resolved instruction without fetching any accounts.
    pub fn decode(&self, decoder: &idl::Decoder<'_>) -> idl::DecodedInstruction {
        decoder.decode_instruction(
            &self.program_id.to_string(),
            &self.idl_accounts(),
            &self.data,
        )
    }

    /// Apply portable schemas without fetching any accounts.
    pub fn decode_schema(&self, schemas: &[idl::ProgramSchema]) -> idl::SchemaDecode {
        idl::decode_instruction(
            schemas,
            &self.program_id.to_string(),
            &self.idl_accounts(),
            &self.data,
        )
    }

    fn idl_accounts(&self) -> Vec<idl::AccountMeta> {
        self.accounts
            .iter()
            .map(|a| idl::AccountMeta {
                pubkey: a.pubkey.to_string(),
                is_signer: a.is_signer,
                is_writable: a.is_writable,
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct AccountMeta {
    pub pubkey: Pubkey,
    pub is_signer: bool,
    pub is_writable: bool,
}

fn base64<S: Serializer>(data: &[u8], s: S) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_str(&STANDARD.encode(data))
}

fn compute_budget_program() -> Pubkey {
    COMPUTE_BUDGET_PROGRAM.parse().expect("a valid program id")
}

fn invalid(why: impl Into<String>) -> Error {
    err("svm_tx_invalid", why)
}

/// A cursor over wire bytes; every read is bounds-checked.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let out = self
            .bytes
            .get(self.at..self.at + n)
            .ok_or_else(|| invalid(format!("truncated at byte {}", self.at)))?;
        self.at += n;
        Ok(out)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("take returns N bytes"))
    }

    /// A compact-u16 length: 1 to 3 bytes, 7 bits each, canonical only.
    fn len(&mut self) -> Result<usize> {
        let mut value = 0usize;
        for i in 0..3 {
            let b = self.byte()?;
            value |= usize::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 {
                if (i > 0 && b == 0) || value > usize::from(u16::MAX) {
                    return Err(invalid(format!("bad compact length at byte {}", self.at)));
                }
                return Ok(value);
            }
        }
        Err(invalid(format!("bad compact length at byte {}", self.at)))
    }

    fn vec(&mut self) -> Result<Vec<u8>> {
        let n = self.len()?;
        Ok(self.take(n)?.to_vec())
    }

    fn end(&self) -> Result<()> {
        match self.bytes.len() - self.at {
            0 => Ok(()),
            n => Err(invalid(format!("{n} trailing bytes"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::chain::fake;
    use crate::chain::svm;
    use crate::testing::ready;

    /// A v0 swap as a venue returns it, unsigned: compute budget, then a
    /// Raydium AMM swap whose token program, pool, vaults and market come from
    /// one lookup table (writable entries 1, 2, 3; read-only 0, 4).
    const V0_TX: &str = "AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACAAQACBH6MCIdgv94d3c8ywX8gm4JC7lKq8TH6zYjQ6ixtCwbyYDLCAMevWidab0pML5QPtMTjJSlAU8Rc/OiZrIaTZecDBkZv5SEXMv/srbpyw5vnvIzlu8X3EmssQ5s6QAAAAEvZScQ2AsM/IHeQ7RajUkyhuZdc8SGiqQz/7H34torNAAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8CAgAFAkANAwADBwcEBQYIAQARCUBCDwAAAAAAMBsPAAAAAAABGY8fTDpFImPUE7LNF+vLwaDliHNk5iYaEqgXkuoWWj4DAQIDAgAE";
    /// The lookup table account's data: header, then five addresses.
    const ALT_DATA: &str = "AQAAAP//////////gLLmDgAAAAAAAX6MCIdgv94d3c8ywX8gm4JC7lKq8TH6zYjQ6ixtCwbyAAAG3fbh12Whk9mbdspWIi2TVkPFodQzb3StYwoq/v8AqT1uRy5npG6mtL0Lq539NeK0xy8dbVnC6rlclCVzrSLxuHDhLdN5iRVh0un6jyZDGDTrc28vJPwqKk3/H9XcpN/yy7m3YO3bGFcGMDBjrTPXtXKW6gLU4DNeMc6vpMxC3Q0HUagoLaYTBf4pnDe5mOWEcdsRNQNzEPi+EEWmCvbu";
    /// A legacy SOL transfer of 5000 lamports.
    const LEGACY_TX: &str = "AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABAAEDfowIh2C/3h3dzzLBfyCbgkLuUqrxMfrNiNDqLG0LBvJgMsIAx69aJ1pvSkwvlA+0xOMlKUBTxFz86JmshpNl5wAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8BAgIAAQwCAAAAiBMAAAAAAAA=";

    /// A v1 transfer plus a memo, unsigned, with every config value set:
    /// signers PAYER and read-only USER; read-only System, Memo and one
    /// account. Generated by the host's v1 compiler.
    const V1_TX: &str = "gQIBAx8AAAAAAQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHwIGfowIh2C/3h3dzzLBfyCbgkLuUqrxMfrNiNDqLG0LBvJgMsIAx69aJ1pvSkwvlA+0xOMlKUBTxFz86JmshpNl5z1uRy5npG6mtL0Lq539NeK0xy8dbVnC6rlclCVzrSLxAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFSlNamSkhBk0k6HFg2jh8fDW13bySu4HkH6hAQQVEjbhw4S3TeYkVYdLp+o8mQxg063NvLyT8KipN/x/V3KTfUMMAAAAAAAAwVwUAAAAQAAAAAQADAgwABAINAAACAgAAAIgTAAAAAAAAAQVhb21pLXYxLWNoZWNrAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    /// The same transaction signed: 64 bytes of 0xaa, then 64 of 0xbb.
    const V1_TX_SIGNED: &str = "gQIBAx8AAAAAAQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHwIGfowIh2C/3h3dzzLBfyCbgkLuUqrxMfrNiNDqLG0LBvJgMsIAx69aJ1pvSkwvlA+0xOMlKUBTxFz86JmshpNl5z1uRy5npG6mtL0Lq539NeK0xy8dbVnC6rlclCVzrSLxAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFSlNamSkhBk0k6HFg2jh8fDW13bySu4HkH6hAQQVEjbhw4S3TeYkVYdLp+o8mQxg063NvLyT8KipN/x/V3KTfUMMAAAAAAAAwVwUAAAAQAAAAAQADAgwABAINAAACAgAAAIgTAAAAAAAAAQVhb21pLXYxLWNoZWNrqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqru7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7s=";
    /// A v1 SOL transfer of 5000 lamports with no config.
    const V1_MINIMAL_TX: &str = "gQEAAQAAAAAAAQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHwEDfowIh2C/3h3dzzLBfyCbgkLuUqrxMfrNiNDqLG0LBvJgMsIAx69aJ1pvSkwvlA+0xOMlKUBTxFz86JmshpNl5wAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAgIMAAABAgAAAIgTAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";

    const PAYER: &str = "9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM";
    const USER: &str = "7UX2i7SucgLMQcfZ75s3VXmZZY4YRUyJN9X1RgfMoDUi";
    const ALT: &str = "2immgwYNHBbyVQKVGCEkgWpi53bLwWNRMB5G2nbgYV17";

    fn key(s: &str) -> Pubkey {
        s.parse().unwrap()
    }

    fn meta(pubkey: &str, is_signer: bool, is_writable: bool) -> AccountMeta {
        AccountMeta {
            pubkey: key(pubkey),
            is_signer,
            is_writable,
        }
    }

    fn table_account(owner: &str, data: &str) -> Value {
        json!({
            "context": { "slot": 250_000_100 },
            "value": {
                "data": [data, "base64"],
                "executable": false,
                "lamports": 11_000_000,
                "owner": owner,
                "rentEpoch": 18_446_744_073_709_551_615u64,
                "space": 216
            }
        })
    }

    fn expect_table(reply: Value) {
        fake::svm(
            "mainnet-beta",
            "getAccountInfo",
            json!([ALT, { "encoding": "base64" }]),
            reply,
        );
    }

    #[cfg(feature = "svm-idl")]
    #[test]
    fn resolved_transfers_decode_without_rpc() {
        let system = idl::Idl::from_value(json!({
            "name": "system", "version": "1", "address": "11111111111111111111111111111111",
            "framework": "native", "instructions": [{
                "name": "transfer", "native_discriminator": [2,0,0,0],
                "accounts": [{"name": "from"}, {"name": "to"}],
                "args": [{"name": "lamports", "type": "u64"}]
            }]
        }))
        .unwrap();
        let decoder = idl::Decoder {
            idls: &[system],
            wrappers: &[],
        };
        for wire in [LEGACY_TX, V1_MINIMAL_TX] {
            let tx = Transaction::from_base64(wire).unwrap();
            let instructions = tx.message.instructions(&[]).unwrap();
            let schema = idl::ProgramSchema::from_idl(&decoder.idls[0]).unwrap();
            let decoded = instructions.last().unwrap().decode_schema(&[schema]);
            assert_eq!(decoded.status, idl::SchemaStatus::Decoded);
            let ix = instructions.last().unwrap().decode(&decoder);
            assert_eq!(decoded.args, ix.args);
            assert_eq!(ix.args, Some(json!({"lamports": 5000})));
            assert_eq!(ix.accounts[0].meta.pubkey, PAYER);
            assert!(ix.accounts[0].meta.is_signer && ix.accounts[0].meta.is_writable);
            assert_eq!(ix.accounts[1].role.as_ref().unwrap().name, "to");
        }
    }

    #[test]
    fn a_v0_swap_resolves_its_lookup_table() {
        let tx = Transaction::from_base64(V0_TX).unwrap();
        assert!(tx.is_unsigned());
        let message = &tx.message;
        assert_eq!(message.version, Version::V0);
        assert_eq!(message.fee_payer(), &key(PAYER));
        assert_eq!(message.lookups[0].table, key(ALT));
        let table = Table::decode(key(ALT), &STANDARD.decode(ALT_DATA).unwrap()).unwrap();
        let pure = message.wire_instructions(&[table]).unwrap();
        assert!(message.wire_instructions(&[]).is_err());

        expect_table(table_account(TABLE_PROGRAM, ALT_DATA));
        let ixs = ready(message.resolve(&svm("mainnet-beta"))).unwrap();
        fake::done();

        assert_eq!(pure, ixs);
        assert_eq!(ixs.len(), 2);
        assert_eq!(
            ixs[0].program_id,
            key("ComputeBudget111111111111111111111111111111")
        );
        assert_eq!(ixs[0].data, [2, 0x40, 0x0d, 0x03, 0x00]);
        assert!(ixs[0].accounts.is_empty());

        let swap = &ixs[1];
        assert_eq!(
            swap.program_id,
            key("675kPX9MHTjS2zt1qfr1NYHuzeLXfQM9H24wFSUt1Mp8")
        );
        assert_eq!(
            swap.accounts,
            [
                meta("TokenkegQfeYyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", false, false),
                meta("58oQChx4yWmvKdwLLZzBi4ChoCc2fqCUWBkwMihLYQo2", false, true),
                meta("DQyrAcCrDXQ7NeoqGgDCZwBvWDcYmFCjSb9JtteuvPpz", false, true),
                meta("HLmqeL62xR1QoZ1HKKbXRrdN1p3phKpxRMb2VVopvBBz", false, true),
                meta("srmqPvymJeFKQ4zGQed1GFppgkRHL9kaELCbyksJtPX", false, false),
                meta(USER, false, true),
                meta(PAYER, true, true),
            ]
        );
        let staged = serde_json::to_value(swap).unwrap();
        assert_eq!(
            staged["program_id"],
            "675kPX9MHTjS2zt1qfr1NYHuzeLXfQM9H24wFSUt1Mp8"
        );
        assert_eq!(
            staged["accounts"][6],
            json!({ "pubkey": PAYER, "is_signer": true, "is_writable": true })
        );
        assert_eq!(staged["data_base64"], "CUBCDwAAAAAAMBsPAAAAAAA=");
    }

    #[test]
    fn a_legacy_transfer_decodes_without_tables() {
        let tx = Transaction::from_base64(LEGACY_TX).unwrap();
        assert_eq!(tx.message.version, Version::Legacy);
        let ixs = ready(tx.message.resolve(&svm("mainnet-beta"))).unwrap();
        assert_eq!(ixs[0].program_id, key("11111111111111111111111111111111"));
        assert_eq!(
            ixs[0].accounts,
            [meta(PAYER, true, true), meta(USER, false, true)]
        );
        assert_eq!(ixs[0].data[..4], [2, 0, 0, 0]);
    }

    #[test]
    fn malformed_transactions_are_refused() {
        let bytes = STANDARD.decode(V0_TX).unwrap();
        let code = |b: &[u8]| Transaction::decode(b).unwrap_err().code;
        // Truncated anywhere, or with a trailing byte.
        for cut in [0, 1, 64, 66, 100, bytes.len() - 1] {
            assert_eq!(code(&bytes[..cut]), "svm_tx_invalid", "cut at {cut}");
        }
        assert_eq!(code(&[&bytes[..], &[0]].concat()), "svm_tx_invalid");
        // Two signatures for one required signer.
        let two = [&[2][..], &[0; 64], &bytes[1..]].concat();
        assert_eq!(code(&two), "svm_tx_invalid");
        // A v1 message inside a legacy or v0 envelope.
        let mut v1 = bytes.clone();
        v1[65] = 0x81;
        assert_eq!(code(&v1), "svm_tx_invalid");
        // An unknown transaction version.
        assert_eq!(code(&[&[0x82][..], &bytes[1..]].concat()), "svm_tx_invalid");
        // A non-canonical compact key count (0x84 0x00 for 4).
        let padded = [&bytes[..69], &[0x84, 0x00], &bytes[70..]].concat();
        assert_eq!(code(&padded), "svm_tx_invalid");
        // More than a packet.
        assert_eq!(code(&vec![0; PACKET_SIZE + 1]), "svm_tx_invalid");
    }

    #[test]
    fn a_v1_transaction_decodes_its_config_and_instructions() {
        let tx = Transaction::from_base64(V1_TX).unwrap();
        assert!(tx.is_unsigned());
        assert_eq!(tx.signatures.len(), 2);
        let message = &tx.message;
        assert_eq!(message.version, Version::V1);
        assert_eq!(message.fee_payer(), &key(PAYER));
        assert!(message.lookups.is_empty());
        assert_eq!(serde_json::to_value(message.version).unwrap(), "v1");
        assert_eq!(
            message.config,
            TransactionConfig {
                priority_fee: Some(50_000),
                compute_unit_limit: Some(350_000),
                loaded_accounts_data_size_limit: Some(1 << 20),
                heap_size: Some(64 * 1024),
            }
        );
        assert_eq!(
            serde_json::to_value(message.config).unwrap()["computeUnitLimit"],
            350_000
        );

        // No tables, so nothing is read. The config comes back as compute
        // budget instructions: limit, price (50_000 lamports over 350_000
        // units, rounded up), heap frame, loaded data size.
        let ixs = ready(message.resolve(&svm("mainnet-beta"))).unwrap();
        assert_eq!(ixs.len(), 6);
        let budget: Vec<_> = ixs[..4].iter().map(|ix| ix.data.clone()).collect();
        assert!(
            ixs[..4].iter().all(|ix| {
                ix.program_id == key(COMPUTE_BUDGET_PROGRAM) && ix.accounts.is_empty()
            })
        );
        assert_eq!(
            budget,
            [
                [&[2][..], &350_000u32.to_le_bytes()].concat(),
                [&[3][..], &142_858u64.to_le_bytes()].concat(),
                [&[1][..], &(64 * 1024u32).to_le_bytes()].concat(),
                [&[4][..], &(1u32 << 20).to_le_bytes()].concat(),
            ]
        );
        let ixs = &ixs[4..];
        assert_eq!(ixs[0].program_id, key("11111111111111111111111111111111"));
        assert_eq!(
            ixs[0].accounts,
            [
                meta(PAYER, true, true),
                meta("58oQChx4yWmvKdwLLZzBi4ChoCc2fqCUWBkwMihLYQo2", false, true),
            ]
        );
        assert_eq!(ixs[0].data[..4], [2, 0, 0, 0]);
        assert_eq!(
            ixs[1].program_id,
            key("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr")
        );
        assert_eq!(
            ixs[1].accounts,
            [
                meta(USER, true, false),
                meta("DQyrAcCrDXQ7NeoqGgDCZwBvWDcYmFCjSb9JtteuvPpz", false, false),
            ]
        );
        assert_eq!(ixs[1].data, b"aomi-v1-check");

        let signed = Transaction::from_base64(V1_TX_SIGNED).unwrap();
        assert!(!signed.is_unsigned());
        assert_eq!(signed.signatures, [[0xaa; 64], [0xbb; 64]]);
        assert_eq!(signed.message, tx.message);
    }

    #[test]
    fn a_v1_body_budget_instruction_is_dropped() {
        // Make the memo's program the compute budget program: the runtime
        // ignores it in v1, so only the config's budget and the transfer stay.
        let mut message = Transaction::from_base64(V1_TX).unwrap().message;
        message.keys[4] = key(COMPUTE_BUDGET_PROGRAM);
        let wire = message.wire_instructions(&[]).unwrap();
        assert_eq!(wire.len(), message.instructions.len());
        assert!(
            wire.iter()
                .any(|ix| ix.program_id == key(COMPUTE_BUDGET_PROGRAM))
        );
        let ixs = message.instructions(&[]).unwrap();
        assert_eq!(ixs.len(), 5);
        assert_eq!(ixs[4].program_id, key("11111111111111111111111111111111"));
    }

    #[test]
    fn a_fee_without_a_unit_limit_is_not_priced() {
        let config = TransactionConfig {
            priority_fee: Some(5_000),
            ..TransactionConfig::default()
        };
        assert!(config.budget().is_empty());
        assert!(TransactionConfig::default().budget().is_empty());
    }

    #[test]
    fn a_minimal_v1_transfer_has_an_empty_config() {
        let tx = Transaction::from_base64(V1_MINIMAL_TX).unwrap();
        assert_eq!(tx.message.version, Version::V1);
        assert_eq!(tx.message.config, TransactionConfig::default());
        let ixs = ready(tx.message.resolve(&svm("mainnet-beta"))).unwrap();
        assert_eq!(
            ixs[0].accounts,
            [meta(PAYER, true, true), meta(USER, false, true)]
        );
    }

    #[test]
    fn malformed_v1_transactions_are_refused() {
        // Offsets: header 1..4, mask 4..8, counts 40 and 41, keys 42..234,
        // config 234..254 (heap 250..254), instruction headers 254..262,
        // first instruction's accounts at 262.
        let bytes = STANDARD.decode(V1_TX).unwrap();
        let code = |b: &[u8]| Transaction::decode(b).unwrap_err().code;
        let with = |at: usize, value: &[u8]| {
            let mut b = bytes.clone();
            b[at..at + value.len()].copy_from_slice(value);
            b
        };
        for cut in [1, 4, 41, 100, 250, 262, bytes.len() - 64, bytes.len() - 1] {
            assert_eq!(code(&bytes[..cut]), "svm_tx_invalid", "cut at {cut}");
        }
        assert_eq!(code(&[&bytes[..], &[0]].concat()), "svm_tx_invalid");
        // An unknown config bit, and half of the priority fee's two bits.
        assert_eq!(code(&with(4, &[0x3f])), "svm_tx_invalid");
        assert_eq!(code(&with(4, &[0x1d])), "svm_tx_invalid");
        // More than 12 signers, 64 instructions or 64 keys.
        assert_eq!(code(&with(1, &[13])), "svm_tx_invalid");
        assert_eq!(code(&with(40, &[65])), "svm_tx_invalid");
        assert_eq!(code(&with(41, &[65])), "svm_tx_invalid");
        // A repeated key.
        assert_eq!(code(&with(74, &bytes[42..74])), "svm_tx_invalid");
        // A heap size off a 1 KiB boundary, and one past 256 KiB.
        assert_eq!(code(&with(250, &[1])), "svm_tx_invalid");
        assert_eq!(
            code(&with(250, &(257 * 1024u32).to_le_bytes())),
            "svm_tx_invalid"
        );
        // The fee payer as a program, and an account index past the keys.
        assert_eq!(code(&with(254, &[0])), "svm_tx_invalid");
        assert_eq!(code(&with(262, &[6])), "svm_tx_invalid");
        // More than 4096 bytes.
        let mut big = vec![0; V1_MAX_SIZE + 1];
        big[0] = V1_PREFIX;
        assert_eq!(code(&big), "svm_tx_invalid");
    }

    #[test]
    fn bad_lookup_tables_are_refused() {
        let message = Transaction::from_base64(V0_TX).unwrap().message;
        let data = STANDARD.decode(ALT_DATA).unwrap();
        let code = |data: &[u8]| Table::decode(key(ALT), data).unwrap_err().code;
        assert_eq!(code(&data[..TABLE_META_SIZE - 1]), "svm_table_invalid");
        assert_eq!(code(&data[..data.len() - 1]), "svm_table_invalid");
        let mut uninitialized = data.clone();
        uninitialized[0] = 0;
        assert_eq!(code(&uninitialized), "svm_table_invalid");

        // Only three entries: readonly index 4 is out of range.
        let short = Table::decode(key(ALT), &data[..TABLE_META_SIZE + 3 * 32]).unwrap();
        assert_eq!(
            message.instructions(&[short]).unwrap_err().code,
            "svm_table_invalid"
        );
        // A table other than the lookup's.
        let other = Table {
            key: key(PAYER),
            addresses: Vec::new(),
        };
        assert_eq!(
            message.instructions(&[other]).unwrap_err().code,
            "svm_table_invalid"
        );

        expect_table(table_account(PAYER, ALT_DATA));
        expect_table(json!({ "context": { "slot": 1 }, "value": null }));
        for _ in 0..2 {
            let e = ready(message.resolve(&svm("mainnet-beta"))).unwrap_err();
            assert_eq!(e.code, "svm_table_invalid");
        }
        fake::done();
    }

    #[test]
    fn pubkeys_round_trip_base58() {
        assert_eq!(key(ALT).to_string(), ALT);
        assert_eq!(
            "abc".parse::<Pubkey>().unwrap_err().code,
            "svm_pubkey_invalid"
        );
    }
}
