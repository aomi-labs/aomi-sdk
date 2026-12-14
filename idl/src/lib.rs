//! Solana IDL parsing, Borsh encoding and decoding without RPC.
//!
//! [`Decoder::decode_instruction`] decodes a resolved instruction using
//! Anchor or Shank IDLs and optional [`Wrapper`] layouts.

pub mod accounts;
pub mod decoder;
pub mod discriminator;
pub mod encoder;
pub mod envelope;
pub mod events;
pub mod schema;
pub use schema::*;
pub mod types;
pub mod walker;

use thiserror::Error;

pub use decoder::{
    AccountMeta, AccountRole, DecodeStatus, DecodedAccount, DecodedInstruction, Decoder, Wrapper,
};
pub use discriminator::{compute_account_discriminator, compute_ix_discriminator};
pub use encoder::{EncodeError, encode_instruction, encode_value};
pub use envelope::{DecodedIdlAccount, IDL_ACCOUNT_HEADER_LEN, decode_idl_account_data};
pub use types::{Framework, Idl, IdlAccountDef, IdlInstruction};
pub use walker::{WalkError, decode_account_fields, decode_stored_account};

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
