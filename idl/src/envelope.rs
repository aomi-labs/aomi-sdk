//! On-chain Anchor IDL account envelope decode.
//!
//! Anchor stores IDL JSON in a PDA derived from the program id. The account
//! data layout is:
//!
//! ```text
//! [ 0 ..  8]  Anchor account discriminator (opaque to us)
//! [ 8 .. 40]  authority pubkey (32 bytes)
//! [40 .. 44]  data_len: u32 little-endian
//! [44 ..   ]  zlib-compressed JSON of length `data_len`
//! ```
//!
//! This module decodes that envelope — bytes in, decompressed JSON bytes
//! out — without doing any RPC fetch or PDA derivation. The fetch / derive
//! concerns live in `GetProgram` (backlog #13).

use std::io::Read;

use flate2::read::ZlibDecoder;

use crate::{Idl, IdlError};

/// Header byte count: 8-byte Anchor account discriminator + 32-byte authority
/// + 4-byte `data_len`.
pub const IDL_ACCOUNT_HEADER_LEN: usize = 8 + 32 + 4;

/// One decoded IDL account: the authority that may update the on-chain IDL
/// plus the decompressed JSON bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedIdlAccount {
    pub authority: [u8; 32],
    pub json: Vec<u8>,
}

impl DecodedIdlAccount {
    /// Parse the JSON payload into an [`Idl`].
    pub fn parse(&self) -> Result<Idl, IdlError> {
        Idl::from_json_slice(&self.json)
    }
}

/// Decode the on-chain Anchor IDL account envelope into authority + JSON.
pub fn decode_idl_account_data(account_data: &[u8]) -> Result<DecodedIdlAccount, IdlError> {
    if account_data.len() < IDL_ACCOUNT_HEADER_LEN {
        return Err(IdlError::Envelope(format!(
            "account data too short: got {} bytes, need at least {} for header",
            account_data.len(),
            IDL_ACCOUNT_HEADER_LEN
        )));
    }

    let mut authority = [0u8; 32];
    authority.copy_from_slice(&account_data[8..40]);

    let mut len_bytes = [0u8; 4];
    len_bytes.copy_from_slice(&account_data[40..44]);
    let data_len = u32::from_le_bytes(len_bytes) as usize;

    let compressed = account_data
        .get(IDL_ACCOUNT_HEADER_LEN..IDL_ACCOUNT_HEADER_LEN + data_len)
        .ok_or_else(|| {
            IdlError::Envelope(format!(
                "account data shorter than declared data_len={data_len}: total={} header={}",
                account_data.len(),
                IDL_ACCOUNT_HEADER_LEN
            ))
        })?;

    let mut decoder = ZlibDecoder::new(compressed);
    let mut json = Vec::with_capacity(compressed.len() * 4);
    decoder
        .read_to_end(&mut json)
        .map_err(|e| IdlError::Envelope(format!("zlib decode failed: {e}")))?;

    Ok(DecodedIdlAccount { authority, json })
}

impl Idl {
    /// Convenience: decode the on-chain envelope and parse the JSON in one
    /// call. Loses access to the `authority` field — use
    /// [`decode_idl_account_data`] directly when the caller needs both.
    pub fn from_account_data(account_data: &[u8]) -> Result<Self, IdlError> {
        decode_idl_account_data(account_data)?.parse()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;

    /// Build a fake on-chain IDL account envelope around `json_bytes` and
    /// `authority`. Used as the round-trip oracle.
    fn make_envelope(authority: [u8; 32], json_bytes: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(json_bytes).unwrap();
        let compressed = encoder.finish().unwrap();

        let mut out = Vec::with_capacity(IDL_ACCOUNT_HEADER_LEN + compressed.len());
        // 8-byte opaque account discriminator
        out.extend_from_slice(&[0xaa; 8]);
        // authority
        out.extend_from_slice(&authority);
        // data_len LE
        out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        // compressed payload
        out.extend_from_slice(&compressed);
        out
    }

    #[test]
    fn envelope_round_trip_recovers_json_and_authority() {
        let authority = [0x11u8; 32];
        let json = br#"{"name":"x","version":"0.1.0","instructions":[],"accounts":[]}"#;
        let blob = make_envelope(authority, json);

        let decoded = decode_idl_account_data(&blob).expect("decodes");
        assert_eq!(decoded.authority, authority);
        assert_eq!(decoded.json, json);
    }

    #[test]
    fn envelope_round_trip_then_parse_idl() {
        let authority = [0u8; 32];
        let json = br#"{"name":"my_program","version":"0.1.0","instructions":[{"name":"initialize","accounts":[],"args":[]}],"accounts":[]}"#;
        let blob = make_envelope(authority, json);

        let idl = Idl::from_account_data(&blob).expect("parses");
        assert_eq!(idl.name, "my_program");
        assert_eq!(idl.instructions.len(), 1);
        assert_eq!(idl.instructions[0].name, "initialize");
    }

    #[test]
    fn rejects_envelope_shorter_than_header() {
        let blob = vec![0u8; IDL_ACCOUNT_HEADER_LEN - 1];
        let err = decode_idl_account_data(&blob).unwrap_err();
        assert!(matches!(err, IdlError::Envelope(_)));
    }

    #[test]
    fn rejects_envelope_with_truncated_payload() {
        // Header declares 100 bytes of payload but only 10 follow.
        let mut blob = vec![0u8; IDL_ACCOUNT_HEADER_LEN];
        blob[40..44].copy_from_slice(&100u32.to_le_bytes());
        blob.extend_from_slice(&[0u8; 10]);
        let err = decode_idl_account_data(&blob).unwrap_err();
        assert!(matches!(err, IdlError::Envelope(_)));
    }

    #[test]
    fn rejects_envelope_with_bad_zlib_payload() {
        let authority = [0u8; 32];
        let mut blob = vec![0u8; 8];
        blob.extend_from_slice(&authority);
        let garbage = b"this is not zlib";
        blob.extend_from_slice(&(garbage.len() as u32).to_le_bytes());
        blob.extend_from_slice(garbage);
        let err = decode_idl_account_data(&blob).unwrap_err();
        match err {
            IdlError::Envelope(msg) => assert!(msg.contains("zlib")),
            other => panic!("expected Envelope error, got {other:?}"),
        }
    }
}
