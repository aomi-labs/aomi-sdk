//! Generic Solana binary event decoding from `Program data:` or prefixed
//! `Program log:` lines via [`crate::walker`].

use std::borrow::Cow;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::WalkError;
pub use crate::discriminator::compute_event_discriminator;
use crate::discriminator::{PrefixMatch, match_longest_prefix};
use crate::walker::decode_args;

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventSource {
    #[default]
    ProgramData,
    ProgramLog,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramEventSchema {
    pub program_id: String,
    #[serde(default)]
    pub source: EventSource,
    /// Literal prefix stripped before base64 decoding (required for `ProgramLog`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_prefix: Option<String>,
    #[serde(default)]
    pub min_len: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discriminator_len: Option<usize>,
    #[serde(default)]
    pub types: Vec<Value>,
    #[serde(default)]
    pub events: Vec<EventLayout>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventLayout {
    pub name: String,
    #[serde(default)]
    pub prefix: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_name: Option<String>,
    /// `None` recognizes the event by prefix without decoding its body.
    #[serde(default)]
    pub fields: Option<Vec<Value>>,
    #[serde(default)]
    pub allow_trailing: bool,
}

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
    /// Extract base64 payload when `source` and any required `log_prefix` match.
    /// The caller must verify the emitting program against this schema.
    /// The returned program ID comes from the schema alone.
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
            (EventSource::ProgramData, Some(p)) | (EventSource::ProgramLog, Some(p)) => {
                if p.trim().is_empty() {
                    return Ok(None);
                }
                let Some(rest) = body.trim_start().strip_prefix(p) else {
                    return Ok(None);
                };
                rest
            }
            (EventSource::ProgramLog, None) => return Ok(None),
        };
        let bytes = STANDARD.decode(encoded.trim())?;
        self.decode_bytes(&bytes).map(Some)
    }

    /// Decode raw event bytes using longest-nonempty-prefix dispatch.
    /// The caller must verify the emitting program against this schema.
    /// The returned program ID comes from the schema alone.
    pub fn decode_bytes(&self, bytes: &[u8]) -> Result<DecodedEvent, EventDecodeError> {
        let min = self.min_len.max(1);
        if bytes.len() < min {
            return Err(EventDecodeError::TooShort {
                len: bytes.len(),
                min,
            });
        }
        let (layout, discriminator) =
            match match_longest_prefix(&self.events, bytes, |l| l.effective_prefix()) {
                PrefixMatch::Matched { item, prefix } => (item, prefix),
                PrefixMatch::Ambiguous { len } => {
                    return Err(EventDecodeError::AmbiguousPrefix { len });
                }
                PrefixMatch::None => {
                    let n = self
                        .discriminator_len
                        .unwrap_or(self.min_len)
                        .max(1)
                        .min(bytes.len());
                    return Err(EventDecodeError::UnknownDiscriminator {
                        prefix: bytes[..n].to_vec(),
                    });
                }
            };

        let body = &bytes[discriminator.len()..];
        let mut event = DecodedEvent {
            program_id: self.program_id.clone(),
            name: layout.name.clone(),
            discriminator,
            fields: None,
            body_len: body.len(),
            trailing_bytes: 0,
        };
        if let Some(fields) = &layout.fields {
            let (fields, remaining) =
                decode_args(&self.types, false, fields, body).map_err(|source| {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PROG_A: &str = "11111111111111111111111111111111";

    #[test]
    fn event_discriminator_and_anchor_program_data() {
        assert_eq!(
            compute_event_discriminator("SwapEvent"),
            [64, 198, 205, 232, 38, 8, 113, 226]
        );
        assert_ne!(
            compute_event_discriminator("Order"),
            crate::compute_account_discriminator("Order")
        );

        let schema: ProgramEventSchema = serde_json::from_value(json!({
            "program_id": PROG_A, "min_len": 8, "discriminator_len": 8,
            "types": [{"name": "Side", "type": {"kind": "enum", "variants": [{"name": "Bid"}, {"name": "Ask"}]}}],
            "events": [
                {"name": "filled", "anchor_name": "OrderFilled", "fields": [
                    {"name": "maker", "type": "pubkey"}, {"name": "amount", "type": "u64"}, {"name": "side", "type": {"defined": "Side"}}
                ]},
                {"name": "opaque", "anchor_name": "OpaqueEvent", "fields": null}
            ]
        }))
        .unwrap();

        let mut raw = [
            &compute_event_discriminator("OrderFilled")[..],
            &[0x11; 32],
            &42u64.to_le_bytes(),
            &[1],
        ]
        .concat();
        let mut duplicate = schema.clone();
        let fields = duplicate.events[0].fields.as_mut().unwrap();
        fields[1]["name"] = json!("maker");
        assert!(matches!(
            duplicate.decode_bytes(&raw),
            Err(EventDecodeError::Body { .. })
        ));
        let d = schema
            .decode_line(EventSource::ProgramData, &STANDARD.encode(&raw))
            .unwrap()
            .unwrap();
        assert_eq!(
            (d.name.as_str(), d.body_len, d.trailing_bytes),
            ("filled", 41, 0)
        );
        assert_eq!(
            d.fields,
            Some(
                json!({"maker": bs58::encode([0x11; 32]).into_string(), "amount": 42, "side": "Ask"})
            )
        );

        raw.push(0xff);
        assert!(matches!(
            schema.decode_bytes(&raw),
            Err(EventDecodeError::TrailingBytes { bytes: 1, .. })
        ));

        let opaque = [
            &compute_event_discriminator("OpaqueEvent")[..],
            &[7, 8, 9, 10],
        ]
        .concat();
        let d = schema.decode_bytes(&opaque).unwrap();
        assert_eq!(
            (d.name.as_str(), d.fields, d.body_len, d.trailing_bytes),
            ("opaque", None, 4, 0)
        );
    }

    #[test]
    fn prefixed_program_log_and_longest_prefix_ambiguity() {
        let schema: ProgramEventSchema = serde_json::from_value(json!({
            "program_id": PROG_A, "source": "program_log", "log_prefix": "evt_log: ",
            "min_len": 17, "discriminator_len": 1,
            "events": [{"name": "tick", "prefix": [3], "allow_trailing": true,
                "fields": [{"name": "a", "type": "u64"}, {"name": "b", "type": "u64"}]}]
        }))
        .unwrap();

        assert_eq!(
            schema
                .decode_line(EventSource::ProgramLog, "initialize: ok")
                .unwrap(),
            None
        );
        let mut blank = schema.clone();
        blank.log_prefix = Some(String::new());
        assert_eq!(
            blank
                .decode_line(EventSource::ProgramLog, "ordinary prose")
                .unwrap(),
            None
        );
        let payload = [
            &[3u8][..],
            &100u64.to_le_bytes(),
            &200u64.to_le_bytes(),
            &[9, 9],
        ]
        .concat();
        let d = schema
            .decode_line(
                EventSource::ProgramLog,
                &format!("evt_log: {}", STANDARD.encode(&payload)),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            (d.name.as_str(), d.fields, d.trailing_bytes),
            ("tick", Some(json!({"a": 100, "b": 200})), 2)
        );
        assert!(
            matches!(schema.decode_line(EventSource::ProgramLog, &format!("evt_log: {}", STANDARD.encode([9u8; 17]))), Err(EventDecodeError::UnknownDiscriminator { prefix }) if prefix == [9])
        );
        assert!(matches!(
            schema.decode_line(
                EventSource::ProgramLog,
                &format!("evt_log: {}", STANDARD.encode([3u8; 5]))
            ),
            Err(EventDecodeError::TooShort { len: 5, min: 17 })
        ));

        let s: ProgramEventSchema = serde_json::from_value(json!({
            "program_id": PROG_A,
            "events": [{"name": "short", "prefix": [1], "fields": []}, {"name": "long", "prefix": [1, 2], "fields": []}]
        }))
        .unwrap();
        assert_eq!(s.decode_bytes(&[1, 2]).unwrap().name, "long");

        let tie: ProgramEventSchema = serde_json::from_value(json!({
            "program_id": PROG_A,
            "events": [{"name": "a", "prefix": [1, 2], "fields": []}, {"name": "b", "prefix": [1, 2], "fields": []}]
        }))
        .unwrap();
        assert!(matches!(
            tie.decode_bytes(&[1, 2]),
            Err(EventDecodeError::AmbiguousPrefix { len: 2 })
        ));
    }
}
