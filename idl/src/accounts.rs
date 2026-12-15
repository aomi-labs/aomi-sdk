//! Stateless Solana account decoders — raw on-chain bytes to typed
//! [`DecodedAccount`], without RPC, storage, or `solana-sdk`.
//!
//! Covers builtin account layouts (System Program, SPL Token / Token-2022
//! accounts, mints, and TLV extensions, BPF Loader Upgradeable `ProgramData`)
//! plus Anchor accounts backed by [`crate::decode_stored_account`].

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Framework, Idl, decode_stored_account};

/// System Program: account owner for native SOL wallets and nonce accounts.
pub const SYSTEM_PROGRAM_ID: &str = "11111111111111111111111111111111";

/// Classic SPL Token Program.
pub const TOKEN_PROGRAM_ID: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";

/// SPL Token-2022 Program.
pub const TOKEN_2022_PROGRAM_ID: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";

/// BPF Loader Upgradeable: owner of `ProgramData` accounts.
pub const BPF_LOADER_UPGRADEABLE_PROGRAM_ID: &str = "BPFLoaderUpgradeab1e11111111111111111111111";

/// SPL Token Account base layout size in bytes.
pub const TOKEN_ACCOUNT_LEN: usize = 165;

/// SPL Token Mint base layout size in bytes.
pub const TOKEN_MINT_LEN: usize = 82;

/// Token-2022 `AccountType` byte at offset 165 for an extended mint.
pub const ACCOUNT_TYPE_MINT: u8 = 1;

/// Token-2022 `AccountType` byte at offset 165 for an extended token account.
pub const ACCOUNT_TYPE_ACCOUNT: u8 = 2;

const TLV_START_OFFSET: usize = TOKEN_ACCOUNT_LEN + 1;
const PROGRAM_DATA_VARIANT_TAG: u32 = 3;
const MAX_METADATA_STRING_LEN: usize = 4096;
const MAX_ADDITIONAL_METADATA: usize = 1024;

/// Canonical Token-2022 `ExtensionType` names indexed by discriminant (`0..=27`).
const EXTENSION_NAMES: [&str; 28] = [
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
];

fn is_false(b: &bool) -> bool {
    !*b
}

/// Typed decode of an on-chain Solana account. `#[serde(tag = "kind")]` lets
/// JSON consumers branch on the variant directly.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecodedAccount {
    /// System-owned account with empty data — a native SOL wallet.
    User { lamports: u64 },
    /// SPL Token / Token-2022 token account (165-byte base layout + optional
    /// Token-2022 TLV extensions). `partial` is `true` when any TLV extension
    /// or trailing stream framing was malformed.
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
    /// SPL Token / Token-2022 mint (82-byte base layout + optional Token-2022
    /// TLV extensions). `partial` is `true` when any TLV extension or trailing
    /// stream framing was malformed.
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
    /// BPF Loader Upgradeable `ProgramData` account metadata header (ELF body
    /// omitted).
    ProgramData {
        slot: u64,
        upgrade_authority: Option<String>,
    },
    /// Account owned by an Anchor program whose bound IDL matched the owner and
    /// 8-byte discriminator. `fields` is `None` when the Borsh walker fails;
    /// raw `body_bytes_base64` is always preserved.
    Anchor {
        program_id: String,
        type_name: String,
        discriminator_bytes_base64: String,
        fields: Option<Value>,
        body_bytes_base64: String,
    },
    /// Catch-all fallback preserving raw bytes as base64.
    Raw { owner: String, data_base64: String },
}

impl DecodedAccount {
    /// Construct the [`DecodedAccount::Raw`] fallback for `owner` and `data`.
    pub fn raw(owner: impl Into<String>, data: &[u8]) -> Self {
        Self::Raw {
            owner: owner.into(),
            data_base64: STANDARD.encode(data),
        }
    }

    /// Whether decoding preserved partial data due to malformed extensions or
    /// an undecodable Anchor body.
    pub fn is_partial(&self) -> bool {
        match self {
            Self::TokenAccount { partial, .. } | Self::Mint { partial, .. } => *partial,
            Self::Anchor { fields, .. } => fields.is_none(),
            Self::User { .. } | Self::ProgramData { .. } | Self::Raw { .. } => false,
        }
    }
}

/// Which SPL Token program owns a decoded token account or mint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TokenProgramVariant {
    SplToken,
    SplToken2022,
}

/// Lifecycle state byte of an SPL Token account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenAccountState {
    Uninitialized,
    Initialized,
    Frozen,
}

impl TokenAccountState {
    /// Map the on-chain state byte (`0` = uninitialized, `1` = initialized,
    /// `2` = frozen). Returns `None` for any invalid byte rather than silently
    /// normalizing malformed data.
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
    /// Mint-side transfer-fee config with older and newer fee tiers.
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
    /// Mint-side pointer to a metadata account and optional update authority.
    MetadataPointer {
        authority: Option<String>,
        metadata_address: Option<String>,
    },
    /// Mint-side inline metadata (`spl-token-metadata-interface`).
    TokenMetadata {
        update_authority: Option<String>,
        mint: String,
        name: String,
        symbol: String,
        uri: String,
        additional_metadata: Vec<(String, String)>,
    },
    /// Well-formed TLV extension without a typed decoder, retaining its
    /// canonical name (or `"Unknown"`) and raw base64 body.
    Other { name: String, body_base64: String },
    /// Malformed TLV framing or invalid body for a known typed extension,
    /// preserving the raw unparsed bytes.
    Malformed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        reason: String,
        raw_base64: String,
    },
}

/// Decode a Solana account using builtin layouts first, then an optional
/// program-bound Anchor `idl`, falling back to [`DecodedAccount::Raw`].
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

/// Decode builtin program account layouts (System, SPL Token, Token-2022,
/// BPF Loader Upgradeable). Returns `None` if `owner_program_id` is not a
/// supported builtin or `data` does not match its expected base layout.
pub fn decode_builtin(
    owner_program_id: &str,
    lamports: u64,
    data: &[u8],
) -> Option<DecodedAccount> {
    match owner_program_id {
        SYSTEM_PROGRAM_ID => decode_system(lamports, data),
        TOKEN_PROGRAM_ID => decode_token_account(TokenProgramVariant::SplToken, data)
            .or_else(|| decode_mint(TokenProgramVariant::SplToken, data)),
        TOKEN_2022_PROGRAM_ID => decode_token_account(TokenProgramVariant::SplToken2022, data)
            .or_else(|| decode_mint(TokenProgramVariant::SplToken2022, data)),
        BPF_LOADER_UPGRADEABLE_PROGRAM_ID => decode_program_data(data),
        _ => None,
    }
}

/// Decode a System-owned account. Only empty-data accounts decode to
/// [`DecodedAccount::User`]; data-bearing accounts (e.g. nonces) return `None`.
pub fn decode_system(lamports: u64, data: &[u8]) -> Option<DecodedAccount> {
    data.is_empty().then_some(DecodedAccount::User { lamports })
}

/// Decode an SPL Token or Token-2022 account (165-byte base layout, plus
/// trailing Token-2022 TLV extensions when `data[165] == ACCOUNT_TYPE_ACCOUNT`).
///
/// Returns `None` if the base layout itself is invalid. Malformed TLV
/// extensions preserve base fields and valid extensions while surfacing
/// [`DecodedExtension::Malformed`] and `partial = true`.
pub fn decode_token_account(program: TokenProgramVariant, data: &[u8]) -> Option<DecodedAccount> {
    if data.len() != TOKEN_ACCOUNT_LEN
        && !(program == TokenProgramVariant::SplToken2022
            && data.len() > TOKEN_ACCOUNT_LEN
            && data[TOKEN_ACCOUNT_LEN] == ACCOUNT_TYPE_ACCOUNT)
    {
        return None;
    }
    let mut cur = Cursor::new(data);
    let mint = cur.pubkey()?;
    let owner = cur.pubkey()?;
    let amount = cur.u64()?;
    let delegate = cur.coption_pubkey()?;
    let state = TokenAccountState::from_byte(cur.u8()?)?;
    let is_native = cur.coption_u64()?;
    let delegated_amount = cur.u64()?;
    let close_authority = cur.coption_pubkey()?;
    let extensions = token_extensions(program, data, ACCOUNT_TYPE_ACCOUNT);
    let partial = has_malformed_extension(&extensions);
    Some(DecodedAccount::TokenAccount {
        program,
        mint,
        owner,
        amount,
        delegate,
        state,
        is_native,
        delegated_amount,
        close_authority,
        extensions,
        partial,
    })
}

/// Decode an SPL Token or Token-2022 mint (82-byte base layout, plus optional
/// zero-padding to 165, `ACCOUNT_TYPE_MINT`, and TLV extensions for Token-2022).
///
/// Returns `None` if the base layout itself is invalid. Malformed TLV
/// extensions preserve base fields and valid extensions while surfacing
/// [`DecodedExtension::Malformed`] and `partial = true`.
pub fn decode_mint(program: TokenProgramVariant, data: &[u8]) -> Option<DecodedAccount> {
    if data.len() != TOKEN_MINT_LEN
        && !(program == TokenProgramVariant::SplToken2022
            && data.len() > TOKEN_ACCOUNT_LEN
            && data[TOKEN_ACCOUNT_LEN] == ACCOUNT_TYPE_MINT
            && data[TOKEN_MINT_LEN..TOKEN_ACCOUNT_LEN]
                .iter()
                .all(|&b| b == 0))
    {
        return None;
    }
    let mut cur = Cursor::new(data);
    let mint_authority = cur.coption_pubkey()?;
    let supply = cur.u64()?;
    let decimals = cur.u8()?;
    let is_initialized = cur.bool()?;
    let freeze_authority = cur.coption_pubkey()?;
    let extensions = token_extensions(program, data, ACCOUNT_TYPE_MINT);
    let partial = has_malformed_extension(&extensions);
    Some(DecodedAccount::Mint {
        program,
        mint_authority,
        supply,
        decimals,
        is_initialized,
        freeze_authority,
        extensions,
        partial,
    })
}

fn has_malformed_extension(extensions: &[DecodedExtension]) -> bool {
    extensions
        .iter()
        .any(|ext| matches!(ext, DecodedExtension::Malformed { .. }))
}

fn token_extensions(
    program: TokenProgramVariant,
    data: &[u8],
    account_type: u8,
) -> Vec<DecodedExtension> {
    match program {
        TokenProgramVariant::SplToken2022 => decode_token_extensions(data, account_type),
        TokenProgramVariant::SplToken => Vec::new(),
    }
}

/// Walk the Token-2022 TLV extension stream past byte 165. Returns an empty
/// `Vec` when no extensions are present or `data[165] != expect_account_type`.
///
/// Valid extensions before an error are preserved; truncated headers,
/// out-of-bounds lengths, non-zero trailing bytes after the `Uninitialized`
/// terminator, and invalid typed extension bodies emit
/// [`DecodedExtension::Malformed`] with the preserved raw bytes.
pub fn decode_token_extensions(data: &[u8], expect_account_type: u8) -> Vec<DecodedExtension> {
    if data.len() <= TLV_START_OFFSET || data[TOKEN_ACCOUNT_LEN] != expect_account_type {
        return Vec::new();
    }
    let mut cur = Cursor::new(&data[TLV_START_OFFSET..]);
    let mut out = Vec::new();
    while cur.remaining() > 0 {
        let entry_start = cur.off;
        if cur.remaining() < 4 {
            let rest = &cur.buf[entry_start..];
            if rest.iter().any(|&b| b != 0) {
                out.push(malformed(None, "truncated TLV header", rest));
            }
            break;
        }
        let ext_type = cur.u16().expect("checked >= 4 bytes");
        let length = cur.u16().expect("checked >= 4 bytes");
        if ext_type == 0 {
            if length != 0 || cur.buf[cur.off..].iter().any(|&b| b != 0) {
                out.push(malformed(
                    None,
                    "non-zero trailing bytes after TLV terminator",
                    &cur.buf[entry_start..],
                ));
            }
            break;
        }
        let Some(body) = cur.take(usize::from(length)) else {
            out.push(malformed(
                None,
                "truncated TLV entry",
                &cur.buf[entry_start..],
            ));
            break;
        };
        out.push(decode_extension(ext_type, body));
    }
    out
}

/// Decode a BPF Loader Upgradeable `ProgramData` account header (bincode
/// variant tag `3`, `slot: u64`, `upgrade_authority: Option<Pubkey>`).
pub fn decode_program_data(data: &[u8]) -> Option<DecodedAccount> {
    let mut cur = Cursor::new(data);
    if cur.u32()? != PROGRAM_DATA_VARIANT_TAG {
        return None;
    }
    let slot = cur.u64()?;
    let upgrade_authority = match cur.u8()? {
        0 => None,
        1 => Some(cur.pubkey()?),
        _ => return None,
    };
    Some(DecodedAccount::ProgramData {
        slot,
        upgrade_authority,
    })
}

/// Decode an Anchor account against `idl` by verifying `idl.address` matches
/// `owner_program_id`, matching its 8-byte discriminator, and walking the body
/// via [`crate::decode_stored_account`].
///
/// Returns `None` for non-Anchor IDLs, unbound or mismatched IDL program IDs,
/// data shorter than 8 bytes, or unmatched discriminators.
pub fn decode_anchor(idl: &Idl, owner_program_id: &str, data: &[u8]) -> Option<DecodedAccount> {
    if idl.framework != Framework::Anchor
        || idl.address.as_deref() != Some(owner_program_id)
        || owner_program_id.trim().is_empty()
        || data.len() < 8
    {
        return None;
    }
    let (disc, body) = data.split_at(8);
    let matched = idl
        .accounts
        .iter()
        .find(|account| account.discriminator_bytes().as_slice() == disc)?;
    let fields = decode_stored_account(idl, &matched.name, body).ok();
    Some(DecodedAccount::Anchor {
        program_id: owner_program_id.to_owned(),
        type_name: matched.name.clone(),
        discriminator_bytes_base64: STANDARD.encode(disc),
        fields,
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
                .copied()
                .unwrap_or("Unknown")
                .to_owned(),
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
    let mut cur = Cursor::new(body);
    Some(DecodedExtension::TransferFeeConfig {
        transfer_fee_config_authority: cur.optional_nonzero_pubkey()?,
        withdraw_withheld_authority: cur.optional_nonzero_pubkey()?,
        withheld_amount: cur.u64()?,
        older_transfer_fee_epoch: cur.u64()?,
        older_transfer_fee_maximum: cur.u64()?,
        older_transfer_fee_basis_points: cur.u16()?,
        newer_transfer_fee_epoch: cur.u64()?,
        newer_transfer_fee_maximum: cur.u64()?,
        newer_transfer_fee_basis_points: cur.u16()?,
    })
}

fn decode_metadata_pointer(body: &[u8]) -> Option<DecodedExtension> {
    if body.len() != 64 {
        return None;
    }
    let mut cur = Cursor::new(body);
    Some(DecodedExtension::MetadataPointer {
        authority: cur.optional_nonzero_pubkey()?,
        metadata_address: cur.optional_nonzero_pubkey()?,
    })
}

fn decode_token_metadata(body: &[u8]) -> Option<DecodedExtension> {
    let mut cur = Cursor::new(body);
    let update_authority = cur.optional_nonzero_pubkey()?;
    let mint = cur.pubkey()?;
    let name = cur.string()?;
    let symbol = cur.string()?;
    let uri = cur.string()?;
    let count = usize::try_from(cur.u32()?).ok()?;
    if count > MAX_ADDITIONAL_METADATA {
        return None;
    }
    let mut additional_metadata = Vec::with_capacity(count.min(cur.remaining() / 8));
    for _ in 0..count {
        additional_metadata.push((cur.string()?, cur.string()?));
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

/// Bounds-checked little-endian forward byte cursor shared by all fixed and
/// TLV account decoders.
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

    fn optional_nonzero_pubkey(&mut self) -> Option<Option<String>> {
        let raw = self.take(32)?;
        Some((!raw.iter().all(|&b| b == 0)).then(|| bs58::encode(raw).into_string()))
    }

    fn coption_pubkey(&mut self) -> Option<Option<String>> {
        let tag = self.u32()?;
        let raw = self.take(32)?;
        match tag {
            0 => Some(None),
            1 => Some(Some(bs58::encode(raw).into_string())),
            _ => None,
        }
    }

    fn coption_u64(&mut self) -> Option<Option<u64>> {
        let tag = self.u32()?;
        let val = self.u64()?;
        match tag {
            0 => Some(None),
            1 => Some(Some(val)),
            _ => None,
        }
    }

    fn string(&mut self) -> Option<String> {
        let len = usize::try_from(self.u32()?).ok()?;
        if len > MAX_METADATA_STRING_LEN {
            return None;
        }
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const JUPITER_PID: &str = "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4";
    const OTHER_PID: &str = "whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc";

    fn craft_token_account(
        amount: u64,
        state: u8,
        delegate: Option<[u8; 32]>,
        is_native: Option<u64>,
        delegated_amount: u64,
        close_authority: Option<[u8; 32]>,
    ) -> [u8; TOKEN_ACCOUNT_LEN] {
        let mut out = [0u8; TOKEN_ACCOUNT_LEN];
        out[0..32].copy_from_slice(&[0x11; 32]);
        out[32..64].copy_from_slice(&[0x22; 32]);
        out[64..72].copy_from_slice(&amount.to_le_bytes());
        if let Some(d) = delegate {
            out[72..76].copy_from_slice(&1u32.to_le_bytes());
            out[76..108].copy_from_slice(&d);
        }
        out[108] = state;
        if let Some(n) = is_native {
            out[109..113].copy_from_slice(&1u32.to_le_bytes());
            out[113..121].copy_from_slice(&n.to_le_bytes());
        }
        out[121..129].copy_from_slice(&delegated_amount.to_le_bytes());
        if let Some(c) = close_authority {
            out[129..133].copy_from_slice(&1u32.to_le_bytes());
            out[133..165].copy_from_slice(&c);
        }
        out
    }

    fn craft_mint(
        mint_authority: Option<[u8; 32]>,
        supply: u64,
        decimals: u8,
        is_initialized: u8,
        freeze_authority: Option<[u8; 32]>,
    ) -> [u8; TOKEN_MINT_LEN] {
        let mut out = [0u8; TOKEN_MINT_LEN];
        if let Some(a) = mint_authority {
            out[0..4].copy_from_slice(&1u32.to_le_bytes());
            out[4..36].copy_from_slice(&a);
        }
        out[36..44].copy_from_slice(&supply.to_le_bytes());
        out[44] = decimals;
        out[45] = is_initialized;
        if let Some(f) = freeze_authority {
            out[46..50].copy_from_slice(&1u32.to_le_bytes());
            out[50..82].copy_from_slice(&f);
        }
        out
    }

    fn craft_program_data(slot: u64, auth: Option<[u8; 32]>, body_len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(45 + body_len);
        out.extend_from_slice(&PROGRAM_DATA_VARIANT_TAG.to_le_bytes());
        out.extend_from_slice(&slot.to_le_bytes());
        match auth {
            None => out.push(0),
            Some(a) => {
                out.push(1);
                out.extend_from_slice(&a);
            }
        }
        out.extend(std::iter::repeat_n(0xeeu8, body_len));
        out
    }

    fn frame_tlv(base: &[u8], account_type: u8, tlv: &[u8]) -> Vec<u8> {
        let mut out = base.to_vec();
        out.resize(TOKEN_ACCOUNT_LEN, 0);
        out.push(account_type);
        out.extend_from_slice(tlv);
        out
    }

    fn tlv_entry(ext_type: u16, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + body.len());
        out.extend_from_slice(&ext_type.to_le_bytes());
        out.extend_from_slice(&(body.len() as u16).to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    fn anchor_idl(address: Option<&str>, accounts: Value) -> Idl {
        let mut doc = json!({
            "name": "test_program",
            "version": "0.1.0",
            "framework": "anchor",
            "accounts": accounts,
        });
        if let Some(addr) = address {
            doc["address"] = json!(addr);
        }
        Idl::from_value(doc).unwrap()
    }

    #[test]
    fn system_and_program_data_decode_and_reject_invalid() {
        assert_eq!(
            decode_system(1_500_000_000, &[]),
            Some(DecodedAccount::User {
                lamports: 1_500_000_000
            })
        );
        assert!(decode_system(0, &[1, 2, 3]).is_none());

        let auth = [0x77u8; 32];
        assert_eq!(
            decode_program_data(&craft_program_data(309_482_157, Some(auth), 64)),
            Some(DecodedAccount::ProgramData {
                slot: 309_482_157,
                upgrade_authority: Some(bs58::encode(auth).into_string()),
            })
        );
        assert_eq!(
            decode_program_data(&craft_program_data(100, None, 0)),
            Some(DecodedAccount::ProgramData {
                slot: 100,
                upgrade_authority: None,
            })
        );
        assert!(decode_program_data(&[0u8; 10]).is_none());

        let mut bad = vec![0u8; 13];
        bad[0..4].copy_from_slice(&PROGRAM_DATA_VARIANT_TAG.to_le_bytes());
        bad[12] = 0xff;
        assert!(decode_program_data(&bad).is_none());
        bad[12] = 1; // missing 32-byte pubkey
        assert!(decode_program_data(&bad).is_none());
    }

    #[test]
    fn token_account_and_mint_base_layouts_reject_invalid_tags_and_states() {
        let delegate = [0x33u8; 32];
        let close = [0x44u8; 32];
        let full = craft_token_account(
            1_000_000,
            2,
            Some(delegate),
            Some(2_039_280),
            500_000,
            Some(close),
        );
        assert_eq!(
            decode_token_account(TokenProgramVariant::SplToken2022, &full),
            Some(DecodedAccount::TokenAccount {
                program: TokenProgramVariant::SplToken2022,
                mint: bs58::encode([0x11; 32]).into_string(),
                owner: bs58::encode([0x22; 32]).into_string(),
                amount: 1_000_000,
                delegate: Some(bs58::encode(delegate).into_string()),
                state: TokenAccountState::Frozen,
                is_native: Some(2_039_280),
                delegated_amount: 500_000,
                close_authority: Some(bs58::encode(close).into_string()),
                extensions: Vec::new(),
                partial: false,
            })
        );

        // Invalid state byte or COption tag must NOT be normalized — falls back to Raw.
        assert_eq!(
            TokenAccountState::from_byte(0),
            Some(TokenAccountState::Uninitialized)
        );
        assert_eq!(
            TokenAccountState::from_byte(1),
            Some(TokenAccountState::Initialized)
        );
        assert_eq!(
            TokenAccountState::from_byte(2),
            Some(TokenAccountState::Frozen)
        );
        assert_eq!(TokenAccountState::from_byte(3), None);
        assert_eq!(TokenAccountState::from_byte(99), None);

        let bad_state = craft_token_account(1, 99, None, None, 0, None);
        assert!(decode_token_account(TokenProgramVariant::SplToken, &bad_state).is_none());
        assert!(matches!(
            decode_account(TOKEN_PROGRAM_ID, 0, &bad_state, None),
            DecodedAccount::Raw { .. }
        ));

        let mut bad_coption = craft_token_account(1, 1, None, None, 0, None);
        bad_coption[72..76].copy_from_slice(&2u32.to_le_bytes());
        assert!(decode_token_account(TokenProgramVariant::SplToken, &bad_coption).is_none());

        // Mint: valid round-trip + invalid `is_initialized` byte or COption tag rejected.
        let auth = [0x55u8; 32];
        let mint = craft_mint(Some(auth), 1_000_000, 6, 1, None);
        assert_eq!(
            decode_mint(TokenProgramVariant::SplToken, &mint),
            Some(DecodedAccount::Mint {
                program: TokenProgramVariant::SplToken,
                mint_authority: Some(bs58::encode(auth).into_string()),
                supply: 1_000_000,
                decimals: 6,
                is_initialized: true,
                freeze_authority: None,
                extensions: Vec::new(),
                partial: false,
            })
        );
        let bad_init = craft_mint(None, 0, 6, 2, None);
        assert!(decode_mint(TokenProgramVariant::SplToken, &bad_init).is_none());
        assert!(matches!(
            decode_account(TOKEN_PROGRAM_ID, 0, &bad_init, None),
            DecodedAccount::Raw { .. }
        ));

        // Length, account_type, and mint zero-padding guards.
        assert!(decode_token_account(TokenProgramVariant::SplToken, &[0u8; 100]).is_none());
        assert!(decode_mint(TokenProgramVariant::SplToken, &[0u8; 50]).is_none());
        let mut ext_mint = frame_tlv(&mint, ACCOUNT_TYPE_MINT, &[]);
        assert!(decode_mint(TokenProgramVariant::SplToken2022, &ext_mint).is_some());
        assert!(decode_mint(TokenProgramVariant::SplToken, &ext_mint).is_none());
        assert!(decode_token_account(TokenProgramVariant::SplToken2022, &ext_mint).is_none());
        ext_mint[100] = 1; // non-zero in mint-to-165 padding
        assert!(decode_mint(TokenProgramVariant::SplToken2022, &ext_mint).is_none());
    }

    #[test]
    fn token_2022_extensions_typed_unknown_and_zero_padding() {
        // Known untyped + unknown discriminant stay clean (`Other`, not partial).
        let mut tlv = tlv_entry(7, &[]);
        tlv.extend_from_slice(&tlv_entry(99, &[0xa, 0xb]));
        tlv.extend_from_slice(&[0u8; 6]); // zero padding after terminator
        let acct = frame_tlv(
            &craft_token_account(1, 1, None, None, 0, None),
            ACCOUNT_TYPE_ACCOUNT,
            &tlv,
        );
        let decoded = decode_token_account(TokenProgramVariant::SplToken2022, &acct).unwrap();
        assert!(!decoded.is_partial());
        let DecodedAccount::TokenAccount { extensions, .. } = decoded else {
            panic!("expected TokenAccount");
        };
        assert_eq!(
            extensions,
            vec![
                DecodedExtension::Other {
                    name: "ImmutableOwner".into(),
                    body_base64: String::new(),
                },
                DecodedExtension::Other {
                    name: "Unknown".into(),
                    body_base64: STANDARD.encode([0xa, 0xb]),
                },
            ]
        );

        // TransferFeeConfig + MetadataPointer + TokenMetadata on one mint.
        let mut fee = Vec::with_capacity(108);
        fee.extend_from_slice(&[0x11u8; 32]);
        fee.extend_from_slice(&[0u8; 32]);
        fee.extend_from_slice(&1_000u64.to_le_bytes());
        fee.extend_from_slice(&100u64.to_le_bytes());
        fee.extend_from_slice(&500u64.to_le_bytes());
        fee.extend_from_slice(&50u16.to_le_bytes());
        fee.extend_from_slice(&200u64.to_le_bytes());
        fee.extend_from_slice(&1_000u64.to_le_bytes());
        fee.extend_from_slice(&75u16.to_le_bytes());

        let mut ptr = vec![0u8; 32];
        ptr.extend_from_slice(&[0x44u8; 32]);

        let write_str = |out: &mut Vec<u8>, s: &str| {
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        };
        let mut meta = Vec::new();
        meta.extend_from_slice(&[0u8; 32]);
        meta.extend_from_slice(&[0x55u8; 32]);
        write_str(&mut meta, "Wrapped SOL");
        write_str(&mut meta, "wSOL");
        write_str(&mut meta, "https://example.com/metadata.json");
        meta.extend_from_slice(&1u32.to_le_bytes());
        write_str(&mut meta, "decimals_hint");
        write_str(&mut meta, "9");

        let mut mint_tlv = tlv_entry(1, &fee);
        mint_tlv.extend_from_slice(&tlv_entry(18, &ptr));
        mint_tlv.extend_from_slice(&tlv_entry(19, &meta));
        let mint_bytes = frame_tlv(
            &craft_mint(Some([0x55; 32]), 1_000, 6, 1, None),
            ACCOUNT_TYPE_MINT,
            &mint_tlv,
        );
        let decoded_mint = decode_mint(TokenProgramVariant::SplToken2022, &mint_bytes).unwrap();
        assert!(!decoded_mint.is_partial());
        let DecodedAccount::Mint { extensions, .. } = decoded_mint else {
            panic!("expected Mint");
        };
        assert_eq!(
            extensions,
            vec![
                DecodedExtension::TransferFeeConfig {
                    transfer_fee_config_authority: Some(bs58::encode([0x11; 32]).into_string()),
                    withdraw_withheld_authority: None,
                    withheld_amount: 1_000,
                    older_transfer_fee_epoch: 100,
                    older_transfer_fee_maximum: 500,
                    older_transfer_fee_basis_points: 50,
                    newer_transfer_fee_epoch: 200,
                    newer_transfer_fee_maximum: 1_000,
                    newer_transfer_fee_basis_points: 75,
                },
                DecodedExtension::MetadataPointer {
                    authority: None,
                    metadata_address: Some(bs58::encode([0x44; 32]).into_string()),
                },
                DecodedExtension::TokenMetadata {
                    update_authority: None,
                    mint: bs58::encode([0x55; 32]).into_string(),
                    name: "Wrapped SOL".into(),
                    symbol: "wSOL".into(),
                    uri: "https://example.com/metadata.json".into(),
                    additional_metadata: vec![("decimals_hint".into(), "9".into())],
                },
            ]
        );
    }

    #[test]
    fn malformed_tlv_preserves_base_and_valid_extensions_and_marks_partial() {
        let base_acct = craft_token_account(42, 1, None, None, 0, None);
        let base_mint = craft_mint(None, 999, 6, 1, None);

        // 1. Valid extension + truncated TLV entry -> preserves base + valid ext + Malformed.
        let mut tlv = tlv_entry(7, &[]);
        let truncated_tail = [18u8, 0, 64, 0, 1, 2, 3];
        tlv.extend_from_slice(&truncated_tail);
        let decoded = decode_token_account(
            TokenProgramVariant::SplToken2022,
            &frame_tlv(&base_acct, ACCOUNT_TYPE_ACCOUNT, &tlv),
        )
        .unwrap();
        assert!(decoded.is_partial());
        assert_eq!(serde_json::to_value(&decoded).unwrap()["partial"], true);
        let DecodedAccount::TokenAccount {
            amount, extensions, ..
        } = decoded
        else {
            panic!("expected TokenAccount");
        };
        assert_eq!(amount, 42);
        assert_eq!(
            extensions,
            vec![
                DecodedExtension::Other {
                    name: "ImmutableOwner".into(),
                    body_base64: String::new(),
                },
                DecodedExtension::Malformed {
                    name: None,
                    reason: "truncated TLV entry".into(),
                    raw_base64: STANDARD.encode(truncated_tail),
                },
            ]
        );

        // 2. Non-zero trailing bytes after Uninitialized (0) terminator -> Malformed.
        let mut after_zero = tlv_entry(7, &[]);
        let bad_tail = [0u8, 0, 0, 0, 8, 0, 3, 0, 1, 2, 3];
        after_zero.extend_from_slice(&bad_tail);
        let decoded = decode_token_account(
            TokenProgramVariant::SplToken2022,
            &frame_tlv(&base_acct, ACCOUNT_TYPE_ACCOUNT, &after_zero),
        )
        .unwrap();
        assert!(decoded.is_partial());
        let DecodedAccount::TokenAccount { extensions, .. } = decoded else {
            panic!("expected TokenAccount");
        };
        assert_eq!(extensions.len(), 2);
        assert_eq!(
            extensions[1],
            DecodedExtension::Malformed {
                name: None,
                reason: "non-zero trailing bytes after TLV terminator".into(),
                raw_base64: STANDARD.encode(bad_tail),
            }
        );

        // 3. Truncated non-zero header (< 4 bytes) -> Malformed.
        let short_tail = [0xaa, 0xbb];
        let decoded = decode_token_account(
            TokenProgramVariant::SplToken2022,
            &frame_tlv(&base_acct, ACCOUNT_TYPE_ACCOUNT, &short_tail),
        )
        .unwrap();
        assert!(decoded.is_partial());
        let DecodedAccount::TokenAccount { extensions, .. } = decoded else {
            panic!("expected TokenAccount");
        };
        assert_eq!(
            extensions,
            vec![DecodedExtension::Malformed {
                name: None,
                reason: "truncated TLV header".into(),
                raw_base64: STANDARD.encode(short_tail),
            }]
        );

        // 4. Malformed known typed extension body -> Malformed with name, continues stream.
        let mut bad_typed = tlv_entry(1, &[1, 2, 3]); // TransferFeeConfig expects 108 bytes
        bad_typed.extend_from_slice(&tlv_entry(7, &[]));
        let decoded = decode_mint(
            TokenProgramVariant::SplToken2022,
            &frame_tlv(&base_mint, ACCOUNT_TYPE_MINT, &bad_typed),
        )
        .unwrap();
        assert!(decoded.is_partial());
        let DecodedAccount::Mint {
            supply, extensions, ..
        } = decoded
        else {
            panic!("expected Mint");
        };
        assert_eq!(supply, 999);
        assert_eq!(
            extensions,
            vec![
                DecodedExtension::Malformed {
                    name: Some("TransferFeeConfig".into()),
                    reason: "invalid extension body".into(),
                    raw_base64: STANDARD.encode([1, 2, 3]),
                },
                DecodedExtension::Other {
                    name: "ImmutableOwner".into(),
                    body_base64: String::new(),
                },
            ]
        );
    }

    #[test]
    fn anchor_decode_enforces_program_identity_and_preserves_body_on_walk_failure() {
        let disc: [u8; 8] = [10, 20, 30, 40, 50, 60, 70, 80];
        let accounts = json!([
            {
                "name": "TokenLedger",
                "discriminator": disc.to_vec(),
                "type": { "kind": "struct", "fields": [] }
            },
            {
                "name": "Reserve",
                "type": { "kind": "struct", "fields": [{ "name": "version", "type": "u64" }] }
            },
            {
                "name": "BadlySized",
                "discriminator": [1, 2, 3, 4, 5, 6, 7, 8],
                "type": { "kind": "struct", "fields": [{ "name": "amount", "type": "u64" }] }
            }
        ]);

        // Unbound IDL or wrong program owner MUST be rejected even on matching discriminator.
        let unbound = anchor_idl(None, accounts.clone());
        assert!(decode_anchor(&unbound, JUPITER_PID, &disc).is_none());
        let bound = anchor_idl(Some(JUPITER_PID), accounts);
        assert!(decode_anchor(&bound, OTHER_PID, &disc).is_none());
        assert!(matches!(
            decode_account(OTHER_PID, 0, &disc, Some(&bound)),
            DecodedAccount::Raw { owner, .. } if owner == OTHER_PID
        ));

        // Short data & non-Anchor framework rejected.
        assert!(decode_anchor(&bound, JUPITER_PID, &[0u8; 7]).is_none());
        let native = Idl::from_value(json!({
            "address": JUPITER_PID,
            "name": "native_prog",
            "version": "0.1.0",
            "framework": "native",
            "accounts": [{ "name": "Foo", "discriminator": disc.to_vec() }]
        }))
        .unwrap();
        assert!(decode_anchor(&native, JUPITER_PID, &disc).is_none());

        // Matching owner + explicit discriminator.
        let ledger = decode_anchor(&bound, JUPITER_PID, &disc).unwrap();
        assert!(!ledger.is_partial());
        assert_eq!(
            ledger,
            DecodedAccount::Anchor {
                program_id: JUPITER_PID.into(),
                type_name: "TokenLedger".into(),
                discriminator_bytes_base64: STANDARD.encode(disc),
                fields: Some(json!({})),
                body_bytes_base64: String::new(),
            }
        );

        // Derived Anchor discriminator.
        let mut reserve = crate::compute_account_discriminator("Reserve").to_vec();
        reserve.extend_from_slice(&7u64.to_le_bytes());
        assert!(matches!(
            decode_anchor(&bound, JUPITER_PID, &reserve),
            Some(DecodedAccount::Anchor { type_name, fields, .. })
                if type_name == "Reserve" && fields == Some(json!({ "version": 7 }))
        ));

        // Walker failure preserves identification + raw body and reports partial.
        let bad = [1, 2, 3, 4, 5, 6, 7, 8, 0xff, 0xff, 0xff];
        let partial = decode_anchor(&bound, JUPITER_PID, &bad).unwrap();
        assert!(partial.is_partial());
        assert_eq!(
            partial,
            DecodedAccount::Anchor {
                program_id: JUPITER_PID.into(),
                type_name: "BadlySized".into(),
                discriminator_bytes_base64: STANDARD.encode(&bad[..8]),
                fields: None,
                body_bytes_base64: STANDARD.encode([0xff, 0xff, 0xff]),
            }
        );
    }

    #[test]
    fn dispatch_and_json_shapes() {
        assert_eq!(
            serde_json::to_value(decode_account(SYSTEM_PROGRAM_ID, 42, &[], None)).unwrap(),
            json!({ "kind": "user", "lamports": 42 })
        );
        assert_eq!(
            serde_json::to_value(decode_account(SYSTEM_PROGRAM_ID, 0, &[1, 2], None)).unwrap(),
            json!({
                "kind": "raw",
                "owner": SYSTEM_PROGRAM_ID,
                "data_base64": STANDARD.encode([1, 2]),
            })
        );

        // Clean SPL accounts omit empty `extensions` and `partial: false` in JSON.
        let tok_json =
            serde_json::to_value(decode_account(TOKEN_PROGRAM_ID, 0, &[0u8; 165], None)).unwrap();
        assert_eq!(tok_json["kind"], "token_account");
        assert_eq!(tok_json["program"], "spl-token");
        assert_eq!(tok_json["state"], "uninitialized");
        assert!(tok_json.get("extensions").is_none());
        assert!(tok_json.get("partial").is_none());

        let mint_json =
            serde_json::to_value(decode_account(TOKEN_2022_PROGRAM_ID, 0, &[0u8; 82], None))
                .unwrap();
        assert_eq!(mint_json["kind"], "mint");
        assert_eq!(mint_json["program"], "spl-token2022");
        assert!(mint_json.get("extensions").is_none());
        assert!(mint_json.get("partial").is_none());

        let pd = craft_program_data(100, None, 0);
        let decoded_pd = decode_account(BPF_LOADER_UPGRADEABLE_PROGRAM_ID, 0, &pd, None);
        let pd_json = serde_json::to_value(&decoded_pd).unwrap();
        assert_eq!(
            pd_json,
            json!({ "kind": "program_data", "slot": 100, "upgrade_authority": null })
        );
        assert_eq!(
            serde_json::from_value::<DecodedAccount>(pd_json).unwrap(),
            decoded_pd
        );
    }
}
