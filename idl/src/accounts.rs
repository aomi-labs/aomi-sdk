//! Stateless Solana account decoders — raw on-chain bytes to typed
//! [`DecodedAccount`], without RPC, storage, or `solana-sdk`.
//!
//! Covers builtin account layouts (System Program, SPL Token / Token-2022
//! accounts, mints, and TLV extensions, BPF Loader Upgradeable `ProgramData`)
//! plus Anchor accounts backed by [`crate::decode_stored_account`].
//!
//! Note: [`DecodedAccount`] here represents an on-chain account's decoded data
//! body, distinct from [`crate::DecodedAccount`] (which pairs an instruction's
//! [`crate::AccountMeta`] with its IDL [`crate::AccountRole`]).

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

/// Typed decode of a Solana account. `#[serde(tag = "kind")]` lets JSON
/// consumers branch on the variant directly.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecodedAccount {
    /// System-owned account with empty data — a native SOL wallet.
    User { lamports: u64 },
    /// SPL Token / Token-2022 token account (165-byte base layout + optional
    /// Token-2022 TLV extensions).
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
    },
    /// SPL Token / Token-2022 mint (82-byte base layout + optional Token-2022
    /// TLV extensions).
    Mint {
        program: TokenProgramVariant,
        mint_authority: Option<String>,
        supply: u64,
        decimals: u8,
        is_initialized: bool,
        freeze_authority: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        extensions: Vec<DecodedExtension>,
    },
    /// BPF Loader Upgradeable `ProgramData` account metadata header (ELF body
    /// omitted).
    ProgramData {
        slot: u64,
        upgrade_authority: Option<String>,
    },
    /// Account owned by an Anchor program whose IDL matched the 8-byte
    /// discriminator. `fields` is `None` when the Borsh walker fails; raw
    /// `body_bytes_base64` is always preserved.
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
    /// `2` = frozen); unknown bytes conservatively map to `Uninitialized`.
    pub fn from_byte(b: u8) -> Self {
        match b {
            1 => Self::Initialized,
            2 => Self::Frozen,
            _ => Self::Uninitialized,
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
    /// Any extension without a typed decoder (or with a malformed body),
    /// retaining its canonical name (or `"Unknown"`) and raw base64 body.
    Other { name: String, body_base64: String },
}

/// Decode a Solana account using builtin layouts first, then an optional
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

/// Decode builtin program account layouts (System, SPL Token, Token-2022,
/// BPF Loader Upgradeable). Returns `None` if `owner_program_id` is not a
/// supported builtin or `data` does not match its expected layout.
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
pub fn decode_token_account(program: TokenProgramVariant, data: &[u8]) -> Option<DecodedAccount> {
    if data.len() != TOKEN_ACCOUNT_LEN
        && !(program == TokenProgramVariant::SplToken2022
            && data.len() > TOKEN_ACCOUNT_LEN
            && data[TOKEN_ACCOUNT_LEN] == ACCOUNT_TYPE_ACCOUNT)
    {
        return None;
    }
    let mut cur = Cursor::new(data);
    Some(DecodedAccount::TokenAccount {
        program,
        mint: cur.pubkey()?,
        owner: cur.pubkey()?,
        amount: cur.u64()?,
        delegate: cur.coption_pubkey()?,
        state: TokenAccountState::from_byte(cur.u8()?),
        is_native: cur.coption_u64()?,
        delegated_amount: cur.u64()?,
        close_authority: cur.coption_pubkey()?,
        extensions: token_extensions(program, data, ACCOUNT_TYPE_ACCOUNT),
    })
}

/// Decode an SPL Token or Token-2022 mint (82-byte base layout, plus optional
/// zero-padding to 165, `ACCOUNT_TYPE_MINT`, and TLV extensions for Token-2022).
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
    Some(DecodedAccount::Mint {
        program,
        mint_authority: cur.coption_pubkey()?,
        supply: cur.u64()?,
        decimals: cur.u8()?,
        is_initialized: cur.u8()? != 0,
        freeze_authority: cur.coption_pubkey()?,
        extensions: token_extensions(program, data, ACCOUNT_TYPE_MINT),
    })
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
pub fn decode_token_extensions(data: &[u8], expect_account_type: u8) -> Vec<DecodedExtension> {
    if data.len() <= TLV_START_OFFSET || data[TOKEN_ACCOUNT_LEN] != expect_account_type {
        return Vec::new();
    }
    let mut cur = Cursor::new(&data[TLV_START_OFFSET..]);
    let mut out = Vec::new();
    while let Some(ext_type) = cur.u16() {
        let Some(length) = cur.u16() else {
            break;
        };
        if ext_type == 0 {
            break;
        }
        let Some(body) = cur.take(usize::from(length)) else {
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

/// Decode an Anchor account against `idl` by matching its 8-byte discriminator
/// and walking the body via [`crate::decode_stored_account`]. Returns `None`
/// for non-Anchor IDLs, data shorter than 8 bytes, or unmatched discriminators.
pub fn decode_anchor(idl: &Idl, program_id: &str, data: &[u8]) -> Option<DecodedAccount> {
    if idl.framework != Framework::Anchor || data.len() < 8 {
        return None;
    }
    let (disc, body) = data.split_at(8);
    let matched = idl
        .accounts
        .iter()
        .find(|account| account.discriminator_bytes().as_slice() == disc)?;
    let fields = decode_stored_account(idl, &matched.name, body).ok();
    Some(DecodedAccount::Anchor {
        program_id: program_id.to_owned(),
        type_name: matched.name.clone(),
        discriminator_bytes_base64: STANDARD.encode(disc),
        fields,
        body_bytes_base64: STANDARD.encode(body),
    })
}

fn decode_extension(ext_type: u16, body: &[u8]) -> DecodedExtension {
    match ext_type {
        1 => decode_transfer_fee_config(body).unwrap_or_else(|| other("TransferFeeConfig", body)),
        18 => decode_metadata_pointer(body).unwrap_or_else(|| other("MetadataPointer", body)),
        19 => decode_token_metadata(body).unwrap_or_else(|| other("TokenMetadata", body)),
        n => other(
            EXTENSION_NAMES
                .get(usize::from(n))
                .copied()
                .unwrap_or("Unknown"),
            body,
        ),
    }
}

fn other(name: &str, body: &[u8]) -> DecodedExtension {
    DecodedExtension::Other {
        name: name.to_owned(),
        body_base64: STANDARD.encode(body),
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
        Some((tag != 0).then(|| bs58::encode(raw).into_string()))
    }

    fn coption_u64(&mut self) -> Option<Option<u64>> {
        let tag = self.u32()?;
        let val = self.u64()?;
        Some((tag != 0).then_some(val))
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

    struct TokenAccountFixture {
        mint: [u8; 32],
        owner: [u8; 32],
        amount: u64,
        delegate: Option<[u8; 32]>,
        state: u8,
        is_native: Option<u64>,
        delegated_amount: u64,
        close_authority: Option<[u8; 32]>,
    }

    impl Default for TokenAccountFixture {
        fn default() -> Self {
            Self {
                mint: [0x11; 32],
                owner: [0x22; 32],
                amount: 1,
                delegate: None,
                state: 1,
                is_native: None,
                delegated_amount: 0,
                close_authority: None,
            }
        }
    }

    fn craft_token_account(f: TokenAccountFixture) -> [u8; TOKEN_ACCOUNT_LEN] {
        let mut out = [0u8; TOKEN_ACCOUNT_LEN];
        out[0..32].copy_from_slice(&f.mint);
        out[32..64].copy_from_slice(&f.owner);
        out[64..72].copy_from_slice(&f.amount.to_le_bytes());
        if let Some(d) = f.delegate {
            out[72..76].copy_from_slice(&1u32.to_le_bytes());
            out[76..108].copy_from_slice(&d);
        }
        out[108] = f.state;
        if let Some(n) = f.is_native {
            out[109..113].copy_from_slice(&1u32.to_le_bytes());
            out[113..121].copy_from_slice(&n.to_le_bytes());
        }
        out[121..129].copy_from_slice(&f.delegated_amount.to_le_bytes());
        if let Some(c) = f.close_authority {
            out[129..133].copy_from_slice(&1u32.to_le_bytes());
            out[133..165].copy_from_slice(&c);
        }
        out
    }

    fn craft_mint(
        mint_authority: Option<[u8; 32]>,
        supply: u64,
        decimals: u8,
        is_initialized: bool,
        freeze_authority: Option<[u8; 32]>,
    ) -> [u8; TOKEN_MINT_LEN] {
        let mut out = [0u8; TOKEN_MINT_LEN];
        if let Some(a) = mint_authority {
            out[0..4].copy_from_slice(&1u32.to_le_bytes());
            out[4..36].copy_from_slice(&a);
        }
        out[36..44].copy_from_slice(&supply.to_le_bytes());
        out[44] = decimals;
        out[45] = u8::from(is_initialized);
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

    fn anchor_idl(accounts: Value) -> Idl {
        Idl::from_value(json!({
            "name": "test_program",
            "version": "0.1.0",
            "framework": "anchor",
            "accounts": accounts,
        }))
        .unwrap()
    }

    #[test]
    fn system_empty_and_non_empty() {
        assert_eq!(
            decode_system(1_500_000_000, &[]),
            Some(DecodedAccount::User {
                lamports: 1_500_000_000
            })
        );
        assert!(decode_system(0, &[1, 2, 3]).is_none());
    }

    #[test]
    fn token_account_minimal_and_all_options() {
        let mint = [0x11u8; 32];
        let owner = [0x22u8; 32];
        let blob = craft_token_account(TokenAccountFixture {
            mint,
            owner,
            amount: 42,
            ..Default::default()
        });
        assert_eq!(
            decode_token_account(TokenProgramVariant::SplToken, &blob),
            Some(DecodedAccount::TokenAccount {
                program: TokenProgramVariant::SplToken,
                mint: bs58::encode(mint).into_string(),
                owner: bs58::encode(owner).into_string(),
                amount: 42,
                delegate: None,
                state: TokenAccountState::Initialized,
                is_native: None,
                delegated_amount: 0,
                close_authority: None,
                extensions: Vec::new(),
            })
        );

        let delegate = [0x33u8; 32];
        let close = [0x44u8; 32];
        let full = craft_token_account(TokenAccountFixture {
            amount: 1_000_000,
            delegate: Some(delegate),
            state: 2,
            is_native: Some(2_039_280),
            delegated_amount: 500_000,
            close_authority: Some(close),
            ..Default::default()
        });
        let DecodedAccount::TokenAccount {
            program,
            state,
            delegate: d,
            is_native,
            delegated_amount,
            close_authority,
            ..
        } = decode_token_account(TokenProgramVariant::SplToken2022, &full).unwrap()
        else {
            panic!("expected TokenAccount");
        };
        assert_eq!(program, TokenProgramVariant::SplToken2022);
        assert_eq!(state, TokenAccountState::Frozen);
        assert_eq!(d, Some(bs58::encode(delegate).into_string()));
        assert_eq!(is_native, Some(2_039_280));
        assert_eq!(delegated_amount, 500_000);
        assert_eq!(close_authority, Some(bs58::encode(close).into_string()));
    }

    #[test]
    fn token_account_and_mint_length_and_type_guards() {
        assert!(decode_token_account(TokenProgramVariant::SplToken, &[0u8; 100]).is_none());
        assert!(decode_mint(TokenProgramVariant::SplToken, &[0u8; 50]).is_none());

        let mut data = vec![0u8; 200];
        data[44] = 8;
        data[45] = 1;
        data[TOKEN_ACCOUNT_LEN] = ACCOUNT_TYPE_MINT;
        assert!(decode_token_account(TokenProgramVariant::SplToken2022, &data).is_none());
        assert!(matches!(
            decode_mint(TokenProgramVariant::SplToken2022, &data),
            Some(DecodedAccount::Mint { decimals: 8, .. })
        ));
        // Non-zero byte in mint-to-165 padding rejects extended mint.
        data[100] = 1;
        assert!(decode_mint(TokenProgramVariant::SplToken2022, &data).is_none());
        data[100] = 0;

        data[TOKEN_ACCOUNT_LEN] = ACCOUNT_TYPE_ACCOUNT;
        assert!(decode_mint(TokenProgramVariant::SplToken2022, &data).is_none());
        assert!(decode_token_account(TokenProgramVariant::SplToken2022, &data).is_some());

        data[TOKEN_ACCOUNT_LEN] = 0;
        assert!(decode_mint(TokenProgramVariant::SplToken2022, &data).is_none());
        assert!(decode_token_account(TokenProgramVariant::SplToken2022, &data).is_none());

        // Classic SPL Token never accepts trailing extension bytes.
        assert!(decode_token_account(TokenProgramVariant::SplToken, &data).is_none());
        assert!(decode_mint(TokenProgramVariant::SplToken, &data).is_none());

        // Trailing arbitrary bytes after account_type=Account still decode base account.
        let mut ext_acct = craft_token_account(TokenAccountFixture::default()).to_vec();
        ext_acct.push(ACCOUNT_TYPE_ACCOUNT);
        ext_acct.extend_from_slice(&[0xff; 49]);
        assert!(matches!(
            decode_token_account(TokenProgramVariant::SplToken2022, &ext_acct),
            Some(DecodedAccount::TokenAccount { amount: 1, .. })
        ));
    }

    #[test]
    fn mint_round_trip_and_state_byte_mapping() {
        let auth = [0x55u8; 32];
        let blob = craft_mint(Some(auth), 1_000_000_000_000, 6, true, None);
        assert_eq!(
            decode_mint(TokenProgramVariant::SplToken, &blob),
            Some(DecodedAccount::Mint {
                program: TokenProgramVariant::SplToken,
                mint_authority: Some(bs58::encode(auth).into_string()),
                supply: 1_000_000_000_000,
                decimals: 6,
                is_initialized: true,
                freeze_authority: None,
                extensions: Vec::new(),
            })
        );

        assert_eq!(
            TokenAccountState::from_byte(0),
            TokenAccountState::Uninitialized
        );
        assert_eq!(
            TokenAccountState::from_byte(1),
            TokenAccountState::Initialized
        );
        assert_eq!(TokenAccountState::from_byte(2), TokenAccountState::Frozen);
        assert_eq!(
            TokenAccountState::from_byte(99),
            TokenAccountState::Uninitialized
        );
    }

    #[test]
    fn token_2022_extensions_typed_and_fallbacks() {
        // Base only / mismatched account type -> empty.
        assert!(decode_token_extensions(&[0u8; 165], ACCOUNT_TYPE_ACCOUNT).is_empty());
        let mismatched = frame_tlv(&[], ACCOUNT_TYPE_MINT, &tlv_entry(7, &[]));
        assert!(decode_token_extensions(&mismatched, ACCOUNT_TYPE_ACCOUNT).is_empty());

        // Known untyped extension -> Other with canonical name.
        let acct = frame_tlv(
            &craft_token_account(TokenAccountFixture::default()),
            ACCOUNT_TYPE_ACCOUNT,
            &tlv_entry(7, &[]),
        );
        let DecodedAccount::TokenAccount { extensions, .. } =
            decode_token_account(TokenProgramVariant::SplToken2022, &acct).unwrap()
        else {
            panic!("expected TokenAccount");
        };
        assert_eq!(
            extensions,
            vec![DecodedExtension::Other {
                name: "ImmutableOwner".into(),
                body_base64: String::new(),
            }]
        );

        // Unknown discriminant -> "Unknown".
        let unknown = frame_tlv(&[], ACCOUNT_TYPE_ACCOUNT, &tlv_entry(99, &[0xa, 0xb]));
        assert_eq!(
            decode_token_extensions(&unknown, ACCOUNT_TYPE_ACCOUNT),
            vec![DecodedExtension::Other {
                name: "Unknown".into(),
                body_base64: STANDARD.encode([0xa, 0xb]),
            }]
        );

        // TransferFeeConfig (valid + malformed fallback).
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
        let fee_mint = frame_tlv(
            &[0u8; TOKEN_MINT_LEN],
            ACCOUNT_TYPE_MINT,
            &tlv_entry(1, &fee),
        );
        assert_eq!(
            decode_token_extensions(&fee_mint, ACCOUNT_TYPE_MINT),
            vec![DecodedExtension::TransferFeeConfig {
                transfer_fee_config_authority: Some(bs58::encode([0x11u8; 32]).into_string()),
                withdraw_withheld_authority: None,
                withheld_amount: 1_000,
                older_transfer_fee_epoch: 100,
                older_transfer_fee_maximum: 500,
                older_transfer_fee_basis_points: 50,
                newer_transfer_fee_epoch: 200,
                newer_transfer_fee_maximum: 1_000,
                newer_transfer_fee_basis_points: 75,
            }]
        );
        let bad_fee = frame_tlv(&[], ACCOUNT_TYPE_MINT, &tlv_entry(1, &[1, 2, 3]));
        assert!(matches!(
            decode_token_extensions(&bad_fee, ACCOUNT_TYPE_MINT).as_slice(),
            [DecodedExtension::Other { name, .. }] if name == "TransferFeeConfig"
        ));

        // MetadataPointer (valid on mint + malformed fallback).
        let mut ptr = vec![0u8; 32];
        ptr.extend_from_slice(&[0x44u8; 32]);
        let ptr_mint = frame_tlv(
            &craft_mint(Some([0x55u8; 32]), 1_000, 6, true, None),
            ACCOUNT_TYPE_MINT,
            &tlv_entry(18, &ptr),
        );
        let DecodedAccount::Mint {
            supply,
            decimals,
            extensions,
            ..
        } = decode_mint(TokenProgramVariant::SplToken2022, &ptr_mint).unwrap()
        else {
            panic!("expected Mint");
        };
        assert_eq!((supply, decimals), (1_000, 6));
        assert_eq!(
            extensions,
            vec![DecodedExtension::MetadataPointer {
                authority: None,
                metadata_address: Some(bs58::encode([0x44u8; 32]).into_string()),
            }]
        );
        let bad_ptr = frame_tlv(&[], ACCOUNT_TYPE_MINT, &tlv_entry(18, &[0u8; 10]));
        assert!(matches!(
            decode_token_extensions(&bad_ptr, ACCOUNT_TYPE_MINT).as_slice(),
            [DecodedExtension::Other { name, .. }] if name == "MetadataPointer"
        ));

        // Inline TokenMetadata.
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
        let meta_mint = frame_tlv(&[], ACCOUNT_TYPE_MINT, &tlv_entry(19, &meta));
        assert_eq!(
            decode_token_extensions(&meta_mint, ACCOUNT_TYPE_MINT),
            vec![DecodedExtension::TokenMetadata {
                update_authority: None,
                mint: bs58::encode([0x55u8; 32]).into_string(),
                name: "Wrapped SOL".into(),
                symbol: "wSOL".into(),
                uri: "https://example.com/metadata.json".into(),
                additional_metadata: vec![("decimals_hint".into(), "9".into())],
            }]
        );

        // Malformed TokenMetadata (invalid UTF-8) falls back to Other.
        let mut bad_meta = vec![0u8; 64];
        bad_meta.extend_from_slice(&2u32.to_le_bytes());
        bad_meta.extend_from_slice(&[0xff, 0xfe]);
        let bad_meta_mint = frame_tlv(&[], ACCOUNT_TYPE_MINT, &tlv_entry(19, &bad_meta));
        assert!(matches!(
            decode_token_extensions(&bad_meta_mint, ACCOUNT_TYPE_MINT).as_slice(),
            [DecodedExtension::Other { name, .. }] if name == "TokenMetadata"
        ));

        // Sentinel stops stream; truncated body bails cleanly.
        let mut sentinel = Vec::new();
        sentinel.extend_from_slice(&tlv_entry(7, &[]));
        sentinel.extend_from_slice(&tlv_entry(0, &[]));
        sentinel.extend_from_slice(&tlv_entry(8, &[1, 2, 3]));
        let sentinel_data = frame_tlv(&[], ACCOUNT_TYPE_ACCOUNT, &sentinel);
        assert_eq!(
            decode_token_extensions(&sentinel_data, ACCOUNT_TYPE_ACCOUNT).len(),
            1
        );

        let mut truncated = Vec::new();
        truncated.extend_from_slice(&7u16.to_le_bytes());
        truncated.extend_from_slice(&10u16.to_le_bytes());
        truncated.extend_from_slice(&[0u8; 5]);
        let truncated_data = frame_tlv(&[], ACCOUNT_TYPE_ACCOUNT, &truncated);
        assert!(decode_token_extensions(&truncated_data, ACCOUNT_TYPE_ACCOUNT).is_empty());
    }

    #[test]
    fn program_data_valid_and_invalid() {
        let auth = [0x77u8; 32];
        let with_auth = craft_program_data(309_482_157, Some(auth), 1024);
        assert_eq!(
            decode_program_data(&with_auth),
            Some(DecodedAccount::ProgramData {
                slot: 309_482_157,
                upgrade_authority: Some(bs58::encode(auth).into_string()),
            })
        );

        let revoked = craft_program_data(100, None, 256);
        assert_eq!(
            decode_program_data(&revoked),
            Some(DecodedAccount::ProgramData {
                slot: 100,
                upgrade_authority: None,
            })
        );

        assert!(decode_program_data(&[0u8; 10]).is_none());

        let mut wrong_tag = vec![0u8; 13];
        wrong_tag[0..4].copy_from_slice(&2u32.to_le_bytes());
        assert!(decode_program_data(&wrong_tag).is_none());

        let mut bad_opt = vec![0u8; 13];
        bad_opt[0..4].copy_from_slice(&PROGRAM_DATA_VARIANT_TAG.to_le_bytes());
        bad_opt[12] = 0xff;
        assert!(decode_program_data(&bad_opt).is_none());

        // Option=Some but missing pubkey bytes.
        bad_opt[12] = 1;
        assert!(decode_program_data(&bad_opt).is_none());
    }

    #[test]
    fn anchor_decode_explicit_derived_walked_and_fallback() {
        let pid = "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4";
        let disc: [u8; 8] = [10, 20, 30, 40, 50, 60, 70, 80];

        // Short data & non-Anchor framework rejected.
        let empty_idl = anchor_idl(json!([]));
        assert!(decode_anchor(&empty_idl, pid, &[0u8; 7]).is_none());
        let native_idl = Idl::from_value(json!({
            "name": "native_prog",
            "version": "0.1.0",
            "framework": "native",
            "accounts": [{ "name": "Foo", "discriminator": disc.to_vec() }]
        }))
        .unwrap();
        assert!(decode_anchor(&native_idl, pid, &disc).is_none());

        // Explicit discriminator + empty struct.
        let idl = anchor_idl(json!([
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
                "name": "Route",
                "discriminator": [99, 88, 77, 66, 55, 44, 33, 22],
                "type": {
                    "kind": "struct",
                    "fields": [
                        { "name": "mint", "type": "pubkey" },
                        { "name": "amount", "type": "u64" },
                        { "name": "is_native", "type": "bool" }
                    ]
                }
            },
            {
                "name": "BadlySized",
                "discriminator": [1, 2, 3, 4, 5, 6, 7, 8],
                "type": { "kind": "struct", "fields": [{ "name": "amount", "type": "u64" }] }
            }
        ]));

        assert_eq!(
            decode_anchor(&idl, pid, &disc),
            Some(DecodedAccount::Anchor {
                program_id: pid.into(),
                type_name: "TokenLedger".into(),
                discriminator_bytes_base64: STANDARD.encode(disc),
                fields: Some(json!({})),
                body_bytes_base64: String::new(),
            })
        );

        // Legacy derived discriminator.
        let mut reserve = crate::compute_account_discriminator("Reserve").to_vec();
        reserve.extend_from_slice(&7u64.to_le_bytes());
        let DecodedAccount::Anchor {
            type_name, fields, ..
        } = decode_anchor(&idl, pid, &reserve).unwrap()
        else {
            panic!("expected Anchor");
        };
        assert_eq!(type_name, "Reserve");
        assert_eq!(fields, Some(json!({ "version": 7 })));

        // Struct with pubkey + u64 + bool.
        let mint = [0x33u8; 32];
        let mut route = vec![99, 88, 77, 66, 55, 44, 33, 22];
        route.extend_from_slice(&mint);
        route.extend_from_slice(&1_234_567u64.to_le_bytes());
        route.push(1);
        let DecodedAccount::Anchor { fields, .. } = decode_anchor(&idl, pid, &route).unwrap()
        else {
            panic!("expected Anchor");
        };
        assert_eq!(
            fields,
            Some(json!({
                "mint": bs58::encode(mint).into_string(),
                "amount": 1_234_567,
                "is_native": true,
            }))
        );

        // Walker failure preserves identification + raw body.
        let mut bad = vec![1, 2, 3, 4, 5, 6, 7, 8];
        bad.extend_from_slice(&[0xff, 0xff, 0xff]);
        let DecodedAccount::Anchor {
            type_name,
            fields,
            body_bytes_base64,
            ..
        } = decode_anchor(&idl, pid, &bad).unwrap()
        else {
            panic!("expected Anchor");
        };
        assert_eq!(type_name, "BadlySized");
        assert!(fields.is_none());
        assert_eq!(body_bytes_base64, STANDARD.encode([0xff, 0xff, 0xff]));

        // Unmatched discriminator returns None.
        assert!(decode_anchor(&idl, pid, &[99u8; 50]).is_none());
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

        // Classic SPL token account omits empty `extensions` in JSON.
        let tok_json =
            serde_json::to_value(decode_account(TOKEN_PROGRAM_ID, 0, &[0u8; 165], None)).unwrap();
        assert_eq!(tok_json["kind"], "token_account");
        assert_eq!(tok_json["program"], "spl-token");
        assert_eq!(tok_json["state"], "uninitialized");
        assert!(tok_json.get("extensions").is_none());

        let mint_json =
            serde_json::to_value(decode_account(TOKEN_2022_PROGRAM_ID, 0, &[0u8; 82], None))
                .unwrap();
        assert_eq!(mint_json["kind"], "mint");
        assert_eq!(mint_json["program"], "spl-token2022");
        assert!(mint_json.get("extensions").is_none());

        // Short token data -> Raw.
        assert!(matches!(
            decode_account(TOKEN_PROGRAM_ID, 0, &[0u8; 50], None),
            DecodedAccount::Raw { .. }
        ));

        // BPF ProgramData JSON shape.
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

        // Top-level dispatch with an Anchor IDL.
        let pid = "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4";
        let disc: [u8; 8] = [10, 20, 30, 40, 50, 60, 70, 80];
        let idl = anchor_idl(json!([{
            "name": "Route",
            "discriminator": disc.to_vec(),
            "type": { "kind": "struct", "fields": [] }
        }]));
        assert!(matches!(
            decode_account(pid, 0, &disc, Some(&idl)),
            DecodedAccount::Anchor { type_name, .. } if type_name == "Route"
        ));
    }
}
