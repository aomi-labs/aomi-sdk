//! Generic Solana binary event layout decoding.
//!
//! Decodes base64-encoded event payloads carried either in `Program data: <b64>`
//! (such as Anchor `emit!` events) or in prefixed `Program log: <prefix><b64>`
//! lines using [`crate::walker`] — pure schema to JSON with no protocol-specific
//! code and no RPC or `solana-sdk` dependency.

use std::borrow::Cow;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::{Framework, Idl, WalkError, walker::decode_args};

/// `sha256("event:<name>")[0..8]` — Anchor event discriminator.
pub fn compute_event_discriminator(name: &str) -> [u8; 8] {
    crate::discriminator::namespaced("event", name)
}

/// Decode a base64-encoded Anchor event payload and split its 8-byte
/// discriminator from its Borsh body.
pub fn split_anchor_event(encoded: &str) -> Result<([u8; 8], Vec<u8>), EventDecodeError> {
    let bytes = STANDARD.decode(encoded.trim())?;
    let Some((discriminator, body)) = bytes.split_first_chunk::<8>() else {
        return Err(EventDecodeError::TooShort {
            len: bytes.len(),
            min: 8,
        });
    };
    Ok((*discriminator, body.to_vec()))
}

/// Failures surfaced while decoding a binary event payload.
#[derive(Debug, Error)]
pub enum EventDecodeError {
    #[error("invalid base64 event payload: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("event payload too short: got {len} bytes, need at least {min}")]
    TooShort { len: usize, min: usize },
    #[error("unknown event discriminator: {prefix:02x?}")]
    UnknownDiscriminator { prefix: Vec<u8> },
    #[error("ambiguous event prefix of {len} bytes")]
    AmbiguousPrefix { len: usize },
    #[error("failed to decode event `{event}` body ({body_len} bytes): {source}")]
    Body {
        event: String,
        body_len: usize,
        #[source]
        source: WalkError,
    },
    #[error("event `{event}` has {bytes} unexpected trailing bytes")]
    TrailingBytes { event: String, bytes: usize },
}

/// Which Solana runtime log channel carries an encoded binary event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventSource {
    /// `Program data: <base64>`
    #[default]
    ProgramData,
    /// `Program log: <log_prefix><base64>`
    ProgramLog,
}

/// Portable declaration of binary events emitted by one Solana program.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramEventSchema {
    pub program_id: String,
    #[serde(default)]
    pub source: EventSource,
    /// Literal prefix stripped (after `trim_start()`) before base64 decoding.
    /// Required for [`EventSource::ProgramLog`] lines so ordinary prose logs
    /// stay ignored rather than surfacing decode errors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_prefix: Option<String>,
    /// Minimum binary payload length (in bytes) required before prefix dispatch.
    #[serde(default)]
    pub min_len: usize,
    /// Leading byte count captured in [`EventDecodeError::UnknownDiscriminator`].
    /// Defaults to `min_len.max(1)` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discriminator_len: Option<usize>,
    /// IDL `types[]` entries resolved by `{ "defined": ... }` field nodes.
    #[serde(default)]
    pub types: Vec<Value>,
    /// Event layouts recognized for this program and source.
    #[serde(default)]
    pub events: Vec<EventLayout>,
}

/// One event layout inside a [`ProgramEventSchema`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventLayout {
    /// Logical event name returned on [`DecodedEvent::name`].
    pub name: String,
    /// Explicit binary dispatch prefix. Empty prefixes fall back to `anchor_name`.
    #[serde(default)]
    pub prefix: Vec<u8>,
    /// Anchor event identifier hashed as `sha256("event:<anchor_name>")[0..8]`
    /// when `prefix` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_name: Option<String>,
    /// Borsh field descriptors walked by [`crate::walker`]. `None` recognizes
    /// the event by prefix without decoding its body (`DecodedEvent::body_len`
    /// is still populated). `Some([])` declares an empty body.
    #[serde(default)]
    pub fields: Option<Vec<Value>>,
    /// Permit unconsumed trailing bytes after walking `fields`.
    #[serde(default)]
    pub allow_trailing: bool,
}

/// One decoded binary event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DecodedEvent {
    pub program_id: String,
    pub name: String,
    pub discriminator: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<Value>,
    pub body_len: usize,
    pub trailing_bytes: usize,
}

impl EventLayout {
    /// Effective binary dispatch prefix, either explicit or derived from `anchor_name`.
    pub fn effective_prefix(&self) -> Option<Cow<'_, [u8]>> {
        if !self.prefix.is_empty() {
            return Some(Cow::Borrowed(&self.prefix));
        }
        self.anchor_name
            .as_deref()
            .map(|name| Cow::Owned(compute_event_discriminator(name).to_vec()))
    }
}

impl ProgramEventSchema {
    /// Extract the base64 payload from `body` when `source` and any required
    /// `log_prefix` match, then decode the event.
    ///
    /// Returns `Ok(None)` when `source` differs or a required `log_prefix` is absent.
    pub fn decode_line(
        &self,
        source: EventSource,
        body: &str,
    ) -> Result<Option<DecodedEvent>, EventDecodeError> {
        if self.source != source {
            return Ok(None);
        }
        let encoded = match (source, self.log_prefix.as_deref()) {
            (EventSource::ProgramData, None) => body,
            (EventSource::ProgramData, Some(prefix)) | (EventSource::ProgramLog, Some(prefix)) => {
                let Some(rest) = body.trim_start().strip_prefix(prefix) else {
                    return Ok(None);
                };
                rest
            }
            (EventSource::ProgramLog, None) => return Ok(None),
        };
        let bytes = STANDARD.decode(encoded.trim())?;
        self.decode_bytes(&bytes).map(Some)
    }

    /// Decode raw event bytes against this schema's event layouts.
    ///
    /// Longest nonempty prefix wins. Ties return [`EventDecodeError::AmbiguousPrefix`]
    /// regardless of declaration order.
    pub fn decode_bytes(&self, bytes: &[u8]) -> Result<DecodedEvent, EventDecodeError> {
        let min = self.min_len.max(1);
        if bytes.len() < min {
            return Err(EventDecodeError::TooShort {
                len: bytes.len(),
                min,
            });
        }

        let mut longest = 0usize;
        let mut matched: Option<(&EventLayout, Vec<u8>)> = None;
        for layout in &self.events {
            let Some(prefix) = layout.effective_prefix() else {
                continue;
            };
            let n = prefix.len();
            if n > 0 && n >= longest && bytes.starts_with(&prefix) {
                matched = (n > longest).then(|| (layout, prefix.into_owned()));
                longest = n;
            }
        }

        let Some((layout, discriminator)) = matched else {
            if longest > 0 {
                return Err(EventDecodeError::AmbiguousPrefix { len: longest });
            }
            let disc_len = self
                .discriminator_len
                .unwrap_or(self.min_len)
                .max(1)
                .min(bytes.len());
            return Err(EventDecodeError::UnknownDiscriminator {
                prefix: bytes[..disc_len].to_vec(),
            });
        };

        let body = &bytes[discriminator.len()..];
        let mut event = DecodedEvent {
            program_id: self.program_id.clone(),
            name: layout.name.clone(),
            discriminator,
            fields: None,
            body_len: body.len(),
            trailing_bytes: body.len(),
        };
        if let Some(fields) = &layout.fields {
            let (fields, remaining) =
                decode_args(&self.codec(), fields, body).map_err(|source| {
                    EventDecodeError::Body {
                        event: layout.name.clone(),
                        body_len: body.len(),
                        source,
                    }
                })?;
            if !layout.allow_trailing && !remaining.is_empty() {
                return Err(EventDecodeError::TrailingBytes {
                    event: event.name,
                    bytes: remaining.len(),
                });
            }
            event.fields = Some(fields);
            event.trailing_bytes = remaining.len();
        }
        Ok(event)
    }

    fn codec(&self) -> Idl {
        Idl {
            address: Some(self.program_id.clone()),
            name: String::new(),
            version: String::new(),
            spec: None,
            description: None,
            framework: Framework::Anchor,
            types: self.types.clone(),
            instructions: vec![],
            accounts: vec![],
            errors: vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PROG_A: &str = "11111111111111111111111111111111";
    const PROG_B: &str = "22222222222222222222222222222222";

    fn anchor_schema() -> ProgramEventSchema {
        serde_json::from_value::<ProgramEventSchema>(json!({
            "program_id": PROG_A,
            "source": "program_data",
            "min_len": 8,
            "discriminator_len": 8,
            "types": [
                {
                    "name": "Side",
                    "type": {
                        "kind": "enum",
                        "variants": [{ "name": "Bid" }, { "name": "Ask" }]
                    }
                }
            ],
            "events": [
                {
                    "name": "filled",
                    "anchor_name": "OrderFilled",
                    "fields": [
                        { "name": "maker", "type": "pubkey" },
                        { "name": "amount", "type": "u64" },
                        { "name": "side", "type": { "defined": "Side" } }
                    ]
                },
                {
                    "name": "opaque",
                    "anchor_name": "OpaqueEvent",
                    "fields": null
                }
            ]
        }))
        .expect("valid schema")
    }

    fn prefixed_log_schema() -> ProgramEventSchema {
        serde_json::from_value::<ProgramEventSchema>(json!({
            "program_id": PROG_B,
            "source": "program_log",
            "log_prefix": "evt_log: ",
            "min_len": 17,
            "discriminator_len": 1,
            "events": [
                {
                    "name": "tick",
                    "prefix": [3],
                    "allow_trailing": true,
                    "fields": [
                        { "name": "a", "type": "u64" },
                        { "name": "b", "type": "u64" }
                    ]
                }
            ]
        }))
        .expect("valid schema")
    }

    #[test]
    fn event_discriminator_hashes_event_namespace() {
        assert_eq!(
            compute_event_discriminator("SwapEvent"),
            [64, 198, 205, 232, 38, 8, 113, 226]
        );
        assert_ne!(
            compute_event_discriminator("Order"),
            crate::compute_account_discriminator("Order")
        );
    }

    #[test]
    fn split_anchor_event_handles_valid_and_error_cases() {
        let mut raw = compute_event_discriminator("OrderFilled").to_vec();
        raw.extend_from_slice(&[1, 2, 3]);
        let (disc, body) = split_anchor_event(&STANDARD.encode(raw)).expect("splits");
        assert_eq!(disc, compute_event_discriminator("OrderFilled"));
        assert_eq!(body, vec![1, 2, 3]);

        assert!(matches!(
            split_anchor_event("@@@"),
            Err(EventDecodeError::Base64(_))
        ));
        assert!(matches!(
            split_anchor_event(&STANDARD.encode([1, 2, 3])),
            Err(EventDecodeError::TooShort { len: 3, min: 8 })
        ));
    }

    #[test]
    fn decodes_anchor_program_data_with_defined_types_and_opaque_events() {
        let schema = anchor_schema();
        let mut raw = compute_event_discriminator("OrderFilled").to_vec();
        raw.extend_from_slice(&[0x11; 32]);
        raw.extend_from_slice(&42u64.to_le_bytes());
        raw.push(1);

        let decoded = schema
            .decode_line(EventSource::ProgramData, &STANDARD.encode(&raw))
            .expect("decodes")
            .expect("matched");
        assert_eq!(decoded.name, "filled");
        assert_eq!(decoded.body_len, 41);
        assert_eq!(decoded.trailing_bytes, 0);
        assert_eq!(
            decoded.fields,
            Some(json!({
                "maker": bs58::encode([0x11u8; 32]).into_string(),
                "amount": 42,
                "side": "Ask"
            }))
        );

        // Strict by default: trailing bytes fail unless allow_trailing is set.
        raw.push(0xff);
        assert!(matches!(
            schema.decode_bytes(&raw),
            Err(EventDecodeError::TrailingBytes { bytes: 1, .. })
        ));

        // Opaque event preserves body length without fabricating fields.
        let mut opaque = compute_event_discriminator("OpaqueEvent").to_vec();
        opaque.extend_from_slice(&[7, 8, 9, 10]);
        let decoded = schema.decode_bytes(&opaque).expect("opaque");
        assert_eq!(decoded.name, "opaque");
        assert_eq!(decoded.fields, None);
        assert_eq!(decoded.body_len, 4);
    }

    #[test]
    fn decodes_prefixed_program_log_and_ignores_unrelated_prose() {
        let schema = prefixed_log_schema();
        assert_eq!(
            schema
                .decode_line(EventSource::ProgramLog, "initialize: ok")
                .expect("ignored"),
            None
        );

        let mut payload = vec![3u8];
        payload.extend_from_slice(&100u64.to_le_bytes());
        payload.extend_from_slice(&200u64.to_le_bytes());
        payload.extend_from_slice(&[9, 9]); // allowed by allow_trailing
        let line = format!("evt_log: {}", STANDARD.encode(&payload));
        let decoded = schema
            .decode_line(EventSource::ProgramLog, &line)
            .expect("decodes")
            .expect("matched");
        assert_eq!(decoded.name, "tick");
        assert_eq!(decoded.fields, Some(json!({ "a": 100, "b": 200 })));
        assert_eq!(decoded.trailing_bytes, 2);

        let bad_tag = format!("evt_log: {}", STANDARD.encode([9u8; 17]));
        assert!(matches!(
            schema.decode_line(EventSource::ProgramLog, &bad_tag),
            Err(EventDecodeError::UnknownDiscriminator { prefix }) if prefix == vec![9]
        ));

        let short = format!("evt_log: {}", STANDARD.encode([3u8; 5]));
        assert!(matches!(
            schema.decode_line(EventSource::ProgramLog, &short),
            Err(EventDecodeError::TooShort { len: 5, min: 17 })
        ));
    }

    #[test]
    fn longest_prefix_wins_and_ties_are_ambiguous() {
        let schema = serde_json::from_value::<ProgramEventSchema>(json!({
            "program_id": PROG_A,
            "events": [
                { "name": "short", "prefix": [1], "fields": [] },
                { "name": "long", "prefix": [1, 2], "fields": [] }
            ]
        }))
        .unwrap();
        assert_eq!(schema.decode_bytes(&[1, 2]).unwrap().name, "long");

        let tie = serde_json::from_value::<ProgramEventSchema>(json!({
            "program_id": PROG_A,
            "events": [
                { "name": "first", "prefix": [1, 2], "fields": [] },
                { "name": "second", "prefix": [1, 2], "fields": [] }
            ]
        }))
        .unwrap();
        assert!(matches!(
            tie.decode_bytes(&[1, 2]),
            Err(EventDecodeError::AmbiguousPrefix { len: 2 })
        ));
    }
}
