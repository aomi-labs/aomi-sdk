//! Pure-parsing Anchor IDL types.
//!
//! Lifted out of `aomi-tools::svm::idl` so callers that need only the
//! parse-side surface — notably `aomi-guards/build.rs` (manifest schema
//! v3.1 SVM extension, backlog #2b) — can depend on a leaf crate instead
//! of pulling the full `aomi-tools` dep tree (Solana RPC client, anvil,
//! aomi-database, …).
//!
//! Scope:
//!
//! - [`types`]         — canonical [`Idl`] struct + Anchor-shape parser.
//! - [`discriminator`] — `sha256("global:<m>")[0..8]` / `sha256("account:<T>")[0..8]`.
//! - [`envelope`]      — zlib decode of the on-chain Anchor IDL account.
//!
//! Out of scope (stays in `aomi-tools::svm::idl`):
//!
//! - On-chain fetch (`fetch.rs`) — needs `SvmGateway`.
//! - Curated registry loader (`registry/`) — needs `aomi-database`.

pub mod discriminator;
pub mod encoder;
pub mod envelope;
pub mod types;
pub mod walker;

use thiserror::Error;

pub use discriminator::{compute_account_discriminator, compute_ix_discriminator};
pub use encoder::{EncodeError, encode_instruction, encode_value};
pub use envelope::{DecodedIdlAccount, IDL_ACCOUNT_HEADER_LEN, decode_idl_account_data};
pub use types::{Framework, Idl, IdlAccountDef, IdlInstruction};
pub use walker::{
    RESOLVE_DEPTH, WalkError, account_type, check_type, decode_account_fields,
    decode_stored_account, resolve, resolve_present,
};

/// Errors surfaced while parsing / decoding an Anchor IDL.
#[derive(Debug, Error)]
pub enum IdlError {
    #[error("IDL JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("IDL missing required field `{0}`")]
    MissingField(&'static str),
    #[error(
        "IDL discriminator of {len} bytes: an instruction declares at least one, an account eight"
    )]
    BadDiscriminator { len: usize },
    #[error("IDL on-chain envelope decode failed: {0}")]
    Envelope(String),
}
