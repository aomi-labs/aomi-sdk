//! Recorded HTTP exchanges. A request is answered by an unused exchange that
//! matches method, host, path, query, the headers it names and the JSON body.

use std::collections::BTreeMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Exchange {
    pub request: Request,
    pub reply: Reply,
}

/// What the package must send. Path and query are compared as sent (encoded),
/// after the host injected secret slots.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub method: String,
    pub host: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub query: BTreeMap<String, String>,
    /// The exact query string after `?` (order and encoding), in place of `query`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_query: Option<String>,
    /// Headers the request must carry (a string) or must not carry (null), by
    /// lowercase name; other headers are not checked.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, Option<String>>,
    /// A JSON body; absent means no body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    /// JSON pointers into `body` whose sent value is not compared (a clock
    /// reading such as a deadline); each must still be present.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub any: Vec<String>,
    /// A signed Binance-style request: the secret slot (from the case's
    /// `secrets`) whose HMAC-SHA256 the query's trailing `signature` must
    /// equal, as hex, over the literal query bytes before `&signature=`. The
    /// `timestamp` must be digits; `signature` and `timestamp` are left out of
    /// the `query` comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_by: Option<String>,
    /// A header-signed request (`lmts-*`): the secret slot (base64 key) whose
    /// HMAC-SHA256 the `lmts-signature` header must equal, as base64, over
    /// `{lmts-timestamp}\n{METHOD}\n{path and query}\n{body}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_signed_by: Option<String>,
}

/// The recorded upstream reply. A string body is sent as is, any other JSON
/// value serialized.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub status: u16,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

impl Reply {
    /// The body bytes: a string as is, any other value as JSON.
    pub fn body_bytes(&self) -> Vec<u8> {
        match &self.body {
            Value::String(text) => text.clone().into_bytes(),
            other => other.to_string().into_bytes(),
        }
    }
}

/// A request as it reached the upstream: lowercase header names, the path and
/// query as sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub method: String,
    pub host: String,
    pub path: String,
    /// The query string after `?`, empty when there is none.
    pub raw_query: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl Seen {
    /// The query as `name=value` pairs, not decoded; a later pair wins.
    pub fn query(&self) -> BTreeMap<String, String> {
        self.raw_query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                (k.to_owned(), v.to_owned())
            })
            .collect()
    }
}

impl Request {
    /// True when the request `seen` is this one; `secrets` checks signatures.
    pub fn matches(&self, seen: &Seen, secrets: &BTreeMap<String, String>) -> bool {
        let mut query = seen.query();
        if self.signed_by.is_some() {
            query.remove("signature");
            query.remove("timestamp");
        }
        let body = match &self.body {
            None => seen.body.is_empty(),
            Some(want) => serde_json::from_slice::<Value>(&seen.body).is_ok_and(|mut got| {
                self.any
                    .iter()
                    .all(|at| match (got.pointer_mut(at), want.pointer(at)) {
                        (Some(sent), Some(recorded)) => {
                            *sent = recorded.clone();
                            true
                        }
                        _ => false,
                    })
                    && got == *want
            }),
        };
        self.method.eq_ignore_ascii_case(&seen.method)
            && self.host == seen.host
            && self.path == seen.path
            && self
                .raw_query
                .as_ref()
                .map_or(self.query == query, |raw| *raw == seen.raw_query)
            && self.signature_holds(seen, secrets)
            && self.header_signature_holds(seen, secrets)
            && self
                .headers
                .iter()
                .all(|(name, want)| seen.headers.get(name) == want.as_ref())
            && body
    }

    fn signature_holds(&self, seen: &Seen, secrets: &BTreeMap<String, String>) -> bool {
        let Some(slot) = &self.signed_by else {
            return true;
        };
        let Some((signed, signature)) = seen.raw_query.rsplit_once("&signature=") else {
            return false;
        };
        let Some(secret) = secrets.get(slot) else {
            return false;
        };
        let want = super::hex(&hmac(secret.as_bytes(), signed.as_bytes()));
        signature == &want[2..]
            && seen
                .query()
                .get("timestamp")
                .is_some_and(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
    }

    fn header_signature_holds(&self, seen: &Seen, secrets: &BTreeMap<String, String>) -> bool {
        let Some(slot) = &self.header_signed_by else {
            return true;
        };
        let (Some(timestamp), Some(signature), Some(secret)) = (
            seen.headers.get("lmts-timestamp"),
            seen.headers.get("lmts-signature"),
            secrets.get(slot),
        ) else {
            return false;
        };
        let Ok(key) = STANDARD.decode(secret) else {
            return false;
        };
        let query = if seen.raw_query.is_empty() {
            String::new()
        } else {
            format!("?{}", seen.raw_query)
        };
        let prehash = format!(
            "{timestamp}\n{}\n{}{query}\n{}",
            seen.method.to_uppercase(),
            seen.path,
            String::from_utf8_lossy(&seen.body)
        );
        *signature == STANDARD.encode(hmac(&key, prehash.as_bytes()))
            && timestamp.len() == 24
            && timestamp.ends_with('Z')
    }
}

/// HMAC-SHA256 of `message` under `key`.
pub(crate) fn hmac(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(message);
    mac.finalize().into_bytes().to_vec()
}

/// The HTTP exchanges of one case, each consumed by the request it matches.
#[derive(Clone, Debug)]
pub struct Exchanges {
    secrets: BTreeMap<String, String>,
    exchanges: Vec<(Exchange, bool)>,
    unexpected: Vec<String>,
}

impl Exchanges {
    pub fn new(exchanges: Vec<Exchange>, secrets: BTreeMap<String, String>) -> Self {
        Self {
            secrets,
            exchanges: exchanges.into_iter().map(|e| (e, false)).collect(),
            unexpected: Vec::new(),
        }
    }

    /// How many exchanges the case recorded.
    pub fn len(&self) -> usize {
        self.exchanges.len()
    }

    pub fn is_empty(&self) -> bool {
        self.exchanges.is_empty()
    }

    /// The reply of an unused exchange matching `seen`, which it consumes.
    /// `None` logs the request as unexpected; the host then answers 501.
    pub fn answer(&mut self, seen: &Seen) -> Option<Reply> {
        let secrets = &self.secrets;
        let found = self
            .exchanges
            .iter_mut()
            .find(|(e, used)| !used && e.request.matches(seen, secrets));
        match found {
            Some((exchange, used)) => {
                *used = true;
                Some(exchange.reply.clone())
            }
            None => {
                self.unexpected.push(format!("{seen:?}"));
                None
            }
        }
    }

    /// Fails when a request was unexpected or an exchange was never used.
    pub fn finish(&self) -> Result<(), String> {
        if !self.unexpected.is_empty() {
            return Err(format!(
                "unexpected requests: {}",
                self.unexpected.join("; ")
            ));
        }
        let unused: Vec<_> = self
            .exchanges
            .iter()
            .filter(|(_, used)| !used)
            .map(|(e, _)| format!("{} {}{}", e.request.method, e.request.host, e.request.path))
            .collect();
        if !unused.is_empty() {
            return Err(format!("expected requests not made: {}", unused.join("; ")));
        }
        Ok(())
    }
}
