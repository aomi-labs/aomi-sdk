//! Stateless Solana account decoders — raw bytes to typed [`DecodedAccount`],
//! covering System, SPL Token / Token-2022 (+ TLV extensions), BPF Upgradeable
//! `ProgramData`, and program-bound Anchor accounts.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Framework, Idl, decode_stored_account};

pub const SYSTEM_PROGRAM_ID: &str = "11111111111111111111111111111111";
pub const TOKEN_PROGRAM_ID: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
pub const TOKEN_2022_PROGRAM_ID: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
pub const BPF_LOADER_UPGRADEABLE_PROGRAM_ID: &str = "BPFLoaderUpgradeab1e11111111111111111111111";

pub const TOKEN_ACCOUNT_LEN: usize = 165;
// Token-2022 reserves this length for multisig. Byte 165 belongs to a signer key.
const MULTISIG_LEN: usize = 355;
pub const TOKEN_MINT_LEN: usize = 82;
pub const ACCOUNT_TYPE_MINT: u8 = 1;
pub const ACCOUNT_TYPE_ACCOUNT: u8 = 2;

const TLV_START_OFFSET: usize = TOKEN_ACCOUNT_LEN + 1;
const PROGRAM_DATA_VARIANT_TAG: u32 = 3;

const EXTENSION_NAMES: [&str; 29] = [
    "Uninitialized",
    "TransferFeeConfig",
    "TransferFeeAmount",
    "MintCloseAuthority",
    "ConfidentialTransferMint",
    "ConfidentialTransferAccount",
    "DefaultAccountState",
    "ImmutableOwner",
    "MemoTransfer",
    "NonTransferable",
    "InterestBearingConfig",
    "CpiGuard",
    "PermanentDelegate",
    "NonTransferableAccount",
    "TransferHook",
    "TransferHookAccount",
    "ConfidentialTransferFeeConfig",
    "ConfidentialTransferFeeAmount",
    "MetadataPointer",
    "TokenMetadata",
    "GroupPointer",
    "TokenGroup",
    "GroupMemberPointer",
    "TokenGroupMember",
    "ConfidentialMintBurn",
    "ScaledUiAmount",
    "Pausable",
    "PausableAccount",
    "PermissionedBurn",
];

fn is_false(b: &bool) -> bool {
    !*b
}

/// Typed decode of an on-chain Solana account.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecodedAccount {
    User {
        lamports: u64,
    },
    TokenAccount {
        program: TokenProgramVariant,
        mint: String,
        owner: String,
        amount: u64,
        delegate: Option<String>,
        state: TokenAccountState,
        is_native: Option<u64>,
        delegated_amount: u64,
        close_authority: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        extensions: Vec<DecodedExtension>,
        #[serde(default, skip_serializing_if = "is_false")]
        partial: bool,
    },
    Mint {
        program: TokenProgramVariant,
        mint_authority: Option<String>,
        supply: u64,
        decimals: u8,
        is_initialized: bool,
        freeze_authority: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        extensions: Vec<DecodedExtension>,
        #[serde(default, skip_serializing_if = "is_false")]
        partial: bool,
    },
    ProgramData {
        slot: u64,
        upgrade_authority: Option<String>,
    },
    Anchor {
        program_id: String,
        type_name: String,
        discriminator_bytes_base64: String,
        fields: Option<Value>,
        body_bytes_base64: String,
    },
    Raw {
        owner: String,
        data_base64: String,
    },
}

impl DecodedAccount {
    pub fn raw(owner: impl Into<String>, data: &[u8]) -> Self {
        Self::Raw {
            owner: owner.into(),
            data_base64: STANDARD.encode(data),
        }
    }

    /// Whether decoding preserved partial state due to malformed extensions or
    /// an undecodable Anchor body.
    pub fn is_partial(&self) -> bool {
        match self {
            Self::TokenAccount { partial, .. } | Self::Mint { partial, .. } => *partial,
            Self::Anchor { fields, .. } => fields.is_none(),
            Self::User { .. } | Self::ProgramData { .. } | Self::Raw { .. } => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TokenProgramVariant {
    SplToken,
    SplToken2022,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenAccountState {
    Uninitialized,
    Initialized,
    Frozen,
}

impl TokenAccountState {
    /// Map the SPL Token state byte (`0`/`1`/`2`), returning `None` on invalid bytes.
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::Uninitialized),
            1 => Some(Self::Initialized),
            2 => Some(Self::Frozen),
            _ => None,
        }
    }
}

/// One decoded Token-2022 TLV extension entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecodedExtension {
    TransferFeeConfig {
        transfer_fee_config_authority: Option<String>,
        withdraw_withheld_authority: Option<String>,
        withheld_amount: u64,
        older_transfer_fee_epoch: u64,
        older_transfer_fee_maximum: u64,
        older_transfer_fee_basis_points: u16,
        newer_transfer_fee_epoch: u64,
        newer_transfer_fee_maximum: u64,
        newer_transfer_fee_basis_points: u16,
    },
    MetadataPointer {
        authority: Option<String>,
        metadata_address: Option<String>,
    },
    TokenMetadata {
        update_authority: Option<String>,
        mint: String,
        name: String,
        symbol: String,
        uri: String,
        additional_metadata: Vec<(String, String)>,
    },
    /// Well-formed TLV extension without a typed decoder.
    Other { name: String, body_base64: String },
    /// Malformed TLV framing or invalid body for a known typed extension.
    Malformed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        reason: String,
        raw_base64: String,
    },
}

/// Decode a Solana account using builtin layouts first, then a program-bound
/// Anchor `idl`, falling back to [`DecodedAccount::Raw`].
pub fn decode_account(
    owner_program_id: &str,
    lamports: u64,
    data: &[u8],
    idl: Option<&Idl>,
) -> DecodedAccount {
    decode_builtin(owner_program_id, lamports, data)
        .or_else(|| idl.and_then(|idl| decode_anchor(idl, owner_program_id, data)))
        .unwrap_or_else(|| DecodedAccount::raw(owner_program_id, data))
}

pub fn decode_builtin(
    owner_program_id: &str,
    lamports: u64,
    data: &[u8],
) -> Option<DecodedAccount> {
    match owner_program_id {
        SYSTEM_PROGRAM_ID => data.is_empty().then_some(DecodedAccount::User { lamports }),
        TOKEN_PROGRAM_ID => decode_token_account(TokenProgramVariant::SplToken, data)
            .or_else(|| decode_mint(TokenProgramVariant::SplToken, data)),
        TOKEN_2022_PROGRAM_ID => decode_token_account(TokenProgramVariant::SplToken2022, data)
            .or_else(|| decode_mint(TokenProgramVariant::SplToken2022, data)),
        BPF_LOADER_UPGRADEABLE_PROGRAM_ID => decode_program_data(data),
        _ => None,
    }
}

pub fn decode_token_account(program: TokenProgramVariant, data: &[u8]) -> Option<DecodedAccount> {
    if data.len() != TOKEN_ACCOUNT_LEN
        && !(program == TokenProgramVariant::SplToken2022
            && data.len() != MULTISIG_LEN
            && data.len() > TOKEN_ACCOUNT_LEN
            && data[TOKEN_ACCOUNT_LEN] == ACCOUNT_TYPE_ACCOUNT)
    {
        return None;
    }
    let mut c = Cursor::new(data);
    let extensions = if program == TokenProgramVariant::SplToken2022 {
        decode_token_extensions(data, ACCOUNT_TYPE_ACCOUNT)
    } else {
        Vec::new()
    };
    let partial = extensions
        .iter()
        .any(|e| matches!(e, DecodedExtension::Malformed { .. }));
    Some(DecodedAccount::TokenAccount {
        program,
        mint: c.pubkey()?,
        owner: c.pubkey()?,
        amount: c.u64()?,
        delegate: c.coption_pubkey()?,
        state: TokenAccountState::from_byte(c.u8()?)?,
        is_native: c.coption_u64()?,
        delegated_amount: c.u64()?,
        close_authority: c.coption_pubkey()?,
        extensions,
        partial,
    })
}

pub fn decode_mint(program: TokenProgramVariant, data: &[u8]) -> Option<DecodedAccount> {
    if data.len() != TOKEN_MINT_LEN
        && !(program == TokenProgramVariant::SplToken2022
            && data.len() != MULTISIG_LEN
            && data.len() > TOKEN_ACCOUNT_LEN
            && data[TOKEN_ACCOUNT_LEN] == ACCOUNT_TYPE_MINT
            && data[TOKEN_MINT_LEN..TOKEN_ACCOUNT_LEN]
                .iter()
                .all(|&b| b == 0))
    {
        return None;
    }
    let mut c = Cursor::new(data);
    let extensions = if program == TokenProgramVariant::SplToken2022 {
        decode_token_extensions(data, ACCOUNT_TYPE_MINT)
    } else {
        Vec::new()
    };
    let partial = extensions
        .iter()
        .any(|e| matches!(e, DecodedExtension::Malformed { .. }));
    Some(DecodedAccount::Mint {
        program,
        mint_authority: c.coption_pubkey()?,
        supply: c.u64()?,
        decimals: c.u8()?,
        is_initialized: c.bool()?,
        freeze_authority: c.coption_pubkey()?,
        extensions,
        partial,
    })
}

/// Walk Token-2022 TLV extensions past byte 165. Preserves valid entries and
/// emits [`DecodedExtension::Malformed`] for framing errors or invalid typed bodies.
pub fn decode_token_extensions(data: &[u8], expect_account_type: u8) -> Vec<DecodedExtension> {
    if data.len() == MULTISIG_LEN
        || data.len() <= TLV_START_OFFSET
        || data[TOKEN_ACCOUNT_LEN] != expect_account_type
    {
        return Vec::new();
    }
    let mut c = Cursor::new(&data[TLV_START_OFFSET..]);
    let mut out = Vec::new();
    while c.remaining() > 0 {
        let start = c.off;
        if c.remaining() < 4 {
            let rest = &c.buf[start..];
            if rest.iter().any(|&b| b != 0) {
                out.push(malformed(None, "truncated TLV header", rest));
            }
            break;
        }
        let (ext_type, length) = (c.u16().unwrap(), c.u16().unwrap());
        if ext_type == 0 {
            if length != 0 || c.buf[c.off..].iter().any(|&b| b != 0) {
                out.push(malformed(
                    None,
                    "non-zero trailing bytes after TLV terminator",
                    &c.buf[start..],
                ));
            }
            break;
        }
        let Some(body) = c.take(usize::from(length)) else {
            out.push(malformed(None, "truncated TLV entry", &c.buf[start..]));
            break;
        };
        // SPL Token-2022 ExtensionType::get_account_type. Future tags stay opaque.
        if let Some(name) = EXTENSION_NAMES.get(usize::from(ext_type)) {
            let account_only = matches!(ext_type, 2 | 5 | 7 | 8 | 11 | 13 | 15 | 17 | 27);
            if account_only != (expect_account_type == ACCOUNT_TYPE_ACCOUNT) {
                out.push(malformed(Some(name), "wrong account type", body));
                continue;
            }
        }
        out.push(decode_extension(ext_type, body));
    }
    out
}

pub fn decode_program_data(data: &[u8]) -> Option<DecodedAccount> {
    let mut c = Cursor::new(data);
    if c.u32()? != PROGRAM_DATA_VARIANT_TAG {
        return None;
    }
    let slot = c.u64()?;
    let upgrade_authority = match c.u8()? {
        0 => None,
        1 => Some(c.pubkey()?),
        _ => return None,
    };
    Some(DecodedAccount::ProgramData {
        slot,
        upgrade_authority,
    })
}

/// Decode an Anchor account, enforcing `idl.address == Some(owner_program_id)`.
pub fn decode_anchor(idl: &Idl, owner_program_id: &str, data: &[u8]) -> Option<DecodedAccount> {
    if idl.framework != Framework::Anchor
        || idl.address.as_deref() != Some(owner_program_id)
        || owner_program_id.trim().is_empty()
        || data.len() < 8
    {
        return None;
    }
    let (disc, body) = data.split_at(8);
    let mut matches = idl
        .accounts
        .iter()
        .filter(|a| a.discriminator_bytes().as_slice() == disc);
    let matched = matches.next()?;
    if matches.next().is_some()
        || idl
            .accounts
            .iter()
            .filter(|a| a.name == matched.name)
            .count()
            != 1
    {
        return None;
    }
    Some(DecodedAccount::Anchor {
        program_id: owner_program_id.to_owned(),
        type_name: matched.name.clone(),
        discriminator_bytes_base64: STANDARD.encode(disc),
        fields: decode_stored_account(idl, &matched.name, body).ok(),
        body_bytes_base64: STANDARD.encode(body),
    })
}

fn decode_extension(ext_type: u16, body: &[u8]) -> DecodedExtension {
    match ext_type {
        1 => decode_transfer_fee_config(body).unwrap_or_else(|| {
            malformed(Some("TransferFeeConfig"), "invalid extension body", body)
        }),
        18 => decode_metadata_pointer(body)
            .unwrap_or_else(|| malformed(Some("MetadataPointer"), "invalid extension body", body)),
        19 => decode_token_metadata(body)
            .unwrap_or_else(|| malformed(Some("TokenMetadata"), "invalid extension body", body)),
        n => DecodedExtension::Other {
            name: EXTENSION_NAMES
                .get(usize::from(n))
                .map_or_else(|| format!("Unknown({n})"), |name| (*name).to_owned()),
            body_base64: STANDARD.encode(body),
        },
    }
}

fn malformed(name: Option<&str>, reason: &str, raw: &[u8]) -> DecodedExtension {
    DecodedExtension::Malformed {
        name: name.map(str::to_owned),
        reason: reason.to_owned(),
        raw_base64: STANDARD.encode(raw),
    }
}

fn decode_transfer_fee_config(body: &[u8]) -> Option<DecodedExtension> {
    if body.len() != 108 {
        return None;
    }
    let mut c = Cursor::new(body);
    Some(DecodedExtension::TransferFeeConfig {
        transfer_fee_config_authority: c.nonzero_pubkey()?,
        withdraw_withheld_authority: c.nonzero_pubkey()?,
        withheld_amount: c.u64()?,
        older_transfer_fee_epoch: c.u64()?,
        older_transfer_fee_maximum: c.u64()?,
        older_transfer_fee_basis_points: c.u16()?,
        newer_transfer_fee_epoch: c.u64()?,
        newer_transfer_fee_maximum: c.u64()?,
        newer_transfer_fee_basis_points: c.u16()?,
    })
}

fn decode_metadata_pointer(body: &[u8]) -> Option<DecodedExtension> {
    if body.len() != 64 {
        return None;
    }
    let mut c = Cursor::new(body);
    Some(DecodedExtension::MetadataPointer {
        authority: c.nonzero_pubkey()?,
        metadata_address: c.nonzero_pubkey()?,
    })
}

fn decode_token_metadata(body: &[u8]) -> Option<DecodedExtension> {
    let mut c = Cursor::new(body);
    let (update_authority, mint) = (c.nonzero_pubkey()?, c.pubkey()?);
    let (name, symbol, uri) = (c.string()?, c.string()?, c.string()?);
    let count = usize::try_from(c.u32()?).ok()?;
    // The u16 TLV body bounds allocations. Each pair needs two u32 lengths.
    if count > c.remaining() / 8 {
        return None;
    }
    let mut additional_metadata = Vec::with_capacity(count);
    for _ in 0..count {
        additional_metadata.push((c.string()?, c.string()?));
    }
    Some(DecodedExtension::TokenMetadata {
        update_authority,
        mint,
        name,
        symbol,
        uri,
        additional_metadata,
    })
}

struct Cursor<'a> {
    buf: &'a [u8],
    off: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, off: 0 }
    }
    fn remaining(&self) -> usize {
        self.buf.len() - self.off
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.off.checked_add(n)?;
        let slice = self.buf.get(self.off..end)?;
        self.off = end;
        Some(slice)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn bool(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.array()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.array()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.array()?))
    }
    fn pubkey(&mut self) -> Option<String> {
        Some(bs58::encode(self.take(32)?).into_string())
    }
    fn nonzero_pubkey(&mut self) -> Option<Option<String>> {
        let raw = self.take(32)?;
        Some((!raw.iter().all(|&b| b == 0)).then(|| bs58::encode(raw).into_string()))
    }
    fn coption_pubkey(&mut self) -> Option<Option<String>> {
        let (tag, raw) = (self.u32()?, self.take(32)?);
        match tag {
            0 => Some(None),
            1 => Some(Some(bs58::encode(raw).into_string())),
            _ => None,
        }
    }
    fn coption_u64(&mut self) -> Option<Option<u64>> {
        let (tag, val) = (self.u32()?, self.u64()?);
        match tag {
            0 => Some(None),
            1 => Some(Some(val)),
            _ => None,
        }
    }
    fn string(&mut self) -> Option<String> {
        let len = usize::try_from(self.u32()?).ok()?;
        Some(std::str::from_utf8(self.take(len)?).ok()?.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const JUPITER_PID: &str = "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4";
    const OTHER_PID: &str = "whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc";

    fn frame_tlv(base: &[u8], account_type: u8, tlv: &[u8]) -> Vec<u8> {
        let mut out = base.to_vec();
        out.resize(TOKEN_ACCOUNT_LEN, 0);
        out.push(account_type);
        out.extend_from_slice(tlv);
        out
    }

    fn tlv(ext_type: u16, body: &[u8]) -> Vec<u8> {
        [
            &ext_type.to_le_bytes()[..],
            &(body.len() as u16).to_le_bytes(),
            body,
        ]
        .concat()
    }

    fn token_bytes(amount: u64, state: u8) -> [u8; TOKEN_ACCOUNT_LEN] {
        let mut b = [0u8; TOKEN_ACCOUNT_LEN];
        b[0..32].fill(0x11);
        b[32..64].fill(0x22);
        b[64..72].copy_from_slice(&amount.to_le_bytes());
        b[108] = state;
        b
    }

    fn mint_bytes(supply: u64, decimals: u8, init: u8) -> [u8; TOKEN_MINT_LEN] {
        let mut b = [0u8; TOKEN_MINT_LEN];
        b[36..44].copy_from_slice(&supply.to_le_bytes());
        b[44] = decimals;
        b[45] = init;
        b
    }

    #[test]
    fn multisig_signer_bytes_are_not_extension_tags() {
        for tag in [ACCOUNT_TYPE_ACCOUNT, ACCOUNT_TYPE_MINT] {
            let mut data = [0; 355];
            data[TOKEN_ACCOUNT_LEN] = tag;
            assert!(decode_builtin(TOKEN_2022_PROGRAM_ID, 0, &data).is_none());
            assert!(decode_token_extensions(&data, tag).is_empty());
        }
    }

    #[test]
    fn system_program_data_and_base_token_layouts() {
        assert_eq!(
            serde_json::to_value(decode_account(SYSTEM_PROGRAM_ID, 42, &[], None)).unwrap(),
            json!({ "kind": "user", "lamports": 42 })
        );
        assert!(matches!(
            decode_account(SYSTEM_PROGRAM_ID, 0, &[1], None),
            DecodedAccount::Raw { .. }
        ));

        // BPF ProgramData: with authority, revoked, and invalid option tag.
        let mut pd = [
            &PROGRAM_DATA_VARIANT_TAG.to_le_bytes()[..],
            &100u64.to_le_bytes(),
            &[1],
            &[0x77; 32],
        ]
        .concat();
        assert_eq!(
            decode_program_data(&pd),
            Some(DecodedAccount::ProgramData {
                slot: 100,
                upgrade_authority: Some(bs58::encode([0x77; 32]).into_string()),
            })
        );
        pd[12] = 0;
        assert_eq!(
            serde_json::to_value(decode_account(
                BPF_LOADER_UPGRADEABLE_PROGRAM_ID,
                0,
                &pd[..13],
                None
            ))
            .unwrap(),
            json!({ "kind": "program_data", "slot": 100, "upgrade_authority": null })
        );
        pd[12] = 0xff;
        assert!(decode_program_data(&pd[..13]).is_none());

        // Token account & mint: valid decode + strict rejection of invalid state/COption/init/padding.
        let mut acct = token_bytes(42, 2);
        acct[72..76].copy_from_slice(&1u32.to_le_bytes());
        acct[76..108].fill(0x33);
        let decoded = decode_token_account(TokenProgramVariant::SplToken, &acct).unwrap();
        assert!(!decoded.is_partial());
        let v = serde_json::to_value(&decoded).unwrap();
        assert_eq!(
            (
                &v["state"],
                &v["amount"],
                v.get("extensions"),
                v.get("partial")
            ),
            (&json!("frozen"), &json!(42), None, None)
        );

        assert_eq!(TokenAccountState::from_byte(3), None);
        assert!(matches!(
            decode_account(TOKEN_PROGRAM_ID, 0, &token_bytes(1, 99), None),
            DecodedAccount::Raw { .. }
        ));
        acct[72..76].copy_from_slice(&2u32.to_le_bytes()); // invalid COption tag
        assert!(decode_token_account(TokenProgramVariant::SplToken, &acct).is_none());

        let mint = mint_bytes(1_000, 6, 1);
        assert!(matches!(
            decode_mint(TokenProgramVariant::SplToken, &mint),
            Some(DecodedAccount::Mint {
                supply: 1_000,
                decimals: 6,
                is_initialized: true,
                partial: false,
                ..
            })
        ));
        assert!(matches!(
            decode_account(TOKEN_PROGRAM_ID, 0, &mint_bytes(0, 6, 2), None),
            DecodedAccount::Raw { .. }
        ));
        let mut ext_mint = frame_tlv(&mint, ACCOUNT_TYPE_MINT, &[]);
        assert!(decode_mint(TokenProgramVariant::SplToken2022, &ext_mint).is_some());
        assert!(decode_mint(TokenProgramVariant::SplToken, &ext_mint).is_none());
        ext_mint[100] = 1; // non-zero padding
        assert!(decode_mint(TokenProgramVariant::SplToken2022, &ext_mint).is_none());
    }

    #[test]
    fn token_2022_typed_unknown_and_malformed_extensions() {
        let mut fee = vec![0x11u8; 32];
        fee.extend_from_slice(&[0u8; 32]);
        for n in [1_000u64, 100, 500] {
            fee.extend_from_slice(&n.to_le_bytes());
        }
        fee.extend_from_slice(&50u16.to_le_bytes());
        for n in [200u64, 1_000] {
            fee.extend_from_slice(&n.to_le_bytes());
        }
        fee.extend_from_slice(&75u16.to_le_bytes());

        let ptr = [&[0u8; 32][..], &[0x44; 32]].concat();
        let w = |s: &str| [&(s.len() as u32).to_le_bytes()[..], s.as_bytes()].concat();
        let meta = [
            &[0u8; 32][..],
            &[0x55; 32],
            &w("wSOL"),
            &w("SOL"),
            &w("https://x"),
            &1u32.to_le_bytes(),
            &w("k"),
            &w("v"),
        ]
        .concat();

        let long = "x".repeat(4097);
        let large = [
            &[0; 64][..],
            &w(&long),
            &w(""),
            &w(""),
            &1025u32.to_le_bytes(),
            &vec![0; 1025 * 8],
        ]
        .concat();
        assert!(
            matches!(decode_token_metadata(&large), Some(DecodedExtension::TokenMetadata { name, additional_metadata, .. }) if name == long && additional_metadata.len() == 1025)
        );
        assert!(decode_token_metadata(&large[..large.len() - 1]).is_none());
        for (kind, tag) in [(ACCOUNT_TYPE_MINT, 7), (ACCOUNT_TYPE_ACCOUNT, 9)] {
            let frame = frame_tlv(
                &[],
                kind,
                &[tlv(tag, &[]), tlv(98, &[1]), tlv(99, &[1])].concat(),
            );
            let extensions = decode_token_extensions(&frame, kind);
            assert!(matches!(extensions[0], DecodedExtension::Malformed { .. }));
            assert_ne!(extensions[1], extensions[2]);
        }

        let clean_tlv = [
            tlv(1, &fee),
            tlv(18, &ptr),
            tlv(19, &meta),
            tlv(9, &[]),
            tlv(99, &[1]),
            vec![0; 6],
        ]
        .concat();
        let clean = decode_mint(
            TokenProgramVariant::SplToken2022,
            &frame_tlv(&mint_bytes(9, 6, 1), ACCOUNT_TYPE_MINT, &clean_tlv),
        )
        .unwrap();
        assert!(!clean.is_partial());
        let DecodedAccount::Mint { extensions, .. } = clean else {
            panic!()
        };
        assert_eq!(extensions.len(), 5);
        assert!(matches!(
            &extensions[0],
            DecodedExtension::TransferFeeConfig {
                older_transfer_fee_basis_points: 50,
                newer_transfer_fee_basis_points: 75,
                ..
            }
        ));
        assert!(matches!(
            &extensions[1],
            DecodedExtension::MetadataPointer {
                authority: None,
                metadata_address: Some(_)
            }
        ));
        assert!(
            matches!(&extensions[2], DecodedExtension::TokenMetadata { name, additional_metadata, .. } if name == "wSOL" && additional_metadata == &[("k".into(), "v".into())])
        );
        assert_eq!(
            extensions[3],
            DecodedExtension::Other {
                name: "NonTransferable".into(),
                body_base64: String::new()
            }
        );
        assert_eq!(
            extensions[4],
            DecodedExtension::Other {
                name: "Unknown(99)".into(),
                body_base64: STANDARD.encode([1])
            }
        );

        // Malformed TLV streams preserve base + valid extensions and set partial = true.
        let base = token_bytes(42, 1);
        for (tail, expected_reason) in [
            (&[18u8, 0, 64, 0, 1, 2, 3][..], "truncated TLV entry"),
            (
                &[0, 0, 0, 0, 8, 0, 3, 0, 1, 2, 3][..],
                "non-zero trailing bytes after TLV terminator",
            ),
            (&[0xaa, 0xbb][..], "truncated TLV header"),
        ] {
            let data = frame_tlv(
                &base,
                ACCOUNT_TYPE_ACCOUNT,
                &[tlv(7, &[]), tail.to_vec()].concat(),
            );
            let decoded = decode_token_account(TokenProgramVariant::SplToken2022, &data).unwrap();
            assert!(decoded.is_partial());
            assert_eq!(serde_json::to_value(&decoded).unwrap()["partial"], true);
            let DecodedAccount::TokenAccount {
                amount, extensions, ..
            } = decoded
            else {
                panic!()
            };
            assert_eq!(amount, 42);
            assert_eq!(
                extensions[0],
                DecodedExtension::Other {
                    name: "ImmutableOwner".into(),
                    body_base64: String::new()
                }
            );
            assert_eq!(
                extensions[1],
                DecodedExtension::Malformed {
                    name: None,
                    reason: expected_reason.into(),
                    raw_base64: STANDARD.encode(tail)
                }
            );
        }

        // Malformed known typed extension body emits named Malformed and continues walking.
        let bad_typed = [tlv(1, &[1, 2, 3]), tlv(9, &[])].concat();
        let decoded = decode_mint(
            TokenProgramVariant::SplToken2022,
            &frame_tlv(&mint_bytes(99, 6, 1), ACCOUNT_TYPE_MINT, &bad_typed),
        )
        .unwrap();
        assert!(decoded.is_partial());
        let DecodedAccount::Mint {
            supply, extensions, ..
        } = decoded
        else {
            panic!()
        };
        assert_eq!(supply, 99);
        assert_eq!(
            extensions[0],
            DecodedExtension::Malformed {
                name: Some("TransferFeeConfig".into()),
                reason: "invalid extension body".into(),
                raw_base64: STANDARD.encode([1, 2, 3])
            }
        );
        assert_eq!(
            extensions[1],
            DecodedExtension::Other {
                name: "NonTransferable".into(),
                body_base64: String::new()
            }
        );
    }

    #[test]
    fn anchor_enforces_program_identity_and_preserves_body_on_walk_failure() {
        let disc: [u8; 8] = [10, 20, 30, 40, 50, 60, 70, 80];
        let mk_idl = |addr: Option<&str>| {
            let mut doc = json!({
                "name": "p", "version": "0.1.0", "framework": "anchor",
                "accounts": [
                    { "name": "Ledger", "discriminator": disc.to_vec(), "type": { "kind": "struct", "fields": [] } },
                    { "name": "Reserve", "type": { "kind": "struct", "fields": [{ "name": "v", "type": "u64" }] } },
                    { "name": "Sized", "discriminator": [1,2,3,4,5,6,7,8], "type": { "kind": "struct", "fields": [{ "name": "n", "type": "u64" }] } }
                ]
            });
            if let Some(a) = addr {
                doc["address"] = json!(a);
            }
            Idl::from_value(doc).unwrap()
        };

        // Unbound or mismatched IDL program id must be rejected.
        assert!(decode_anchor(&mk_idl(None), JUPITER_PID, &disc).is_none());
        let bound = mk_idl(Some(JUPITER_PID));
        assert!(decode_anchor(&bound, OTHER_PID, &disc).is_none());
        let mut ambiguous = mk_idl(Some(JUPITER_PID));
        ambiguous.accounts[1].discriminator = Some(disc);
        assert!(decode_anchor(&ambiguous, JUPITER_PID, &disc).is_none());
        ambiguous.accounts.reverse();
        assert!(decode_anchor(&ambiguous, JUPITER_PID, &disc).is_none());
        let mut duplicate = mk_idl(Some(JUPITER_PID));
        duplicate.accounts[1].name = "Ledger".into();
        assert!(decode_anchor(&duplicate, JUPITER_PID, &disc).is_none());
        assert!(
            matches!(decode_account(OTHER_PID, 0, &disc, Some(&bound)), DecodedAccount::Raw { owner, .. } if owner == OTHER_PID)
        );

        // Explicit & derived discriminators decode cleanly; walker failure stays partial with raw body.
        assert!(
            !decode_anchor(&bound, JUPITER_PID, &disc)
                .unwrap()
                .is_partial()
        );
        let reserve = [
            &crate::compute_account_discriminator("Reserve")[..],
            &7u64.to_le_bytes(),
        ]
        .concat();
        assert!(
            matches!(decode_anchor(&bound, JUPITER_PID, &reserve), Some(DecodedAccount::Anchor { fields: Some(f), .. }) if f == json!({ "v": 7 }))
        );

        let partial = decode_anchor(&bound, JUPITER_PID, &[1, 2, 3, 4, 5, 6, 7, 8, 0xff]).unwrap();
        assert!(partial.is_partial());
        assert!(
            matches!(partial, DecodedAccount::Anchor { type_name, fields: None, body_bytes_base64, .. } if type_name == "Sized" && body_bytes_base64 == STANDARD.encode([0xff]))
        );
    }
}
