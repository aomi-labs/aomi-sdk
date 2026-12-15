//! Solana IDL parsing, Borsh encoding, and stateless decoding without RPC.
//!
//! Anchor, Shank, Native, and Codama IDLs normalize into [`ProgramSchema`] via
//! [`ProgramSchema::from_idl`] for unified instruction decoding and encoding.
//! On-chain account and event decoders live in [`accounts`] and [`events`].

pub mod accounts;
pub mod discriminator;
pub mod encoder;
pub mod envelope;
pub mod events;
pub mod schema;
pub mod types;
pub mod walker;

use thiserror::Error;

pub use discriminator::{
    compute_account_discriminator, compute_event_discriminator, compute_ix_discriminator,
};
pub use encoder::{EncodeError, encode_instruction, encode_value};
pub use envelope::{DecodedIdlAccount, IDL_ACCOUNT_HEADER_LEN, decode_idl_account_data};
pub use schema::{
    AccountMeta, AccountRole, DecodeStatus, DecodedInstruction, InstructionAccount,
    InstructionSchema, ProgramSchema, SchemaError, SchemaFormat, WrapperLayout, decode_instruction,
};
pub use types::{Framework, Idl, IdlAccountDef, IdlInstruction};
pub use walker::{
    RESOLVE_DEPTH, WalkError, account_type, check_type, decode_account_fields,
    decode_stored_account, resolve, resolve_present,
};

/// Errors surfaced while parsing / decoding an IDL.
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
