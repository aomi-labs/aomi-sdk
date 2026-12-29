//! `permissions.readers`: the exact HTTP requests each position reader may
//! send. A package with an entry here lists every reader that uses HTTP; one
//! left out sends none.

use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::de::{Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A path segment, query or body value: the account the host reads for.
const ACCOUNT: &str = "{account}";
/// A path segment holding one identifier.
const ANY: &str = "{any}";
/// A granted request's body, at most.
pub(crate) const BODY_CAP: usize = 64 * 1024;

/// One request a reader may send. Every query and body field of the request
/// must be named, once; a repeated field is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HttpGrant {
    /// One of `permissions.http`.
    pub host: String,
    /// `GET` or `POST`.
    pub method: GrantMethod,
    /// The exact path. A segment may be `{account}`, the account that is read,
    /// or `{any}`, one identifier.
    pub path: String,
    /// The query fields it may have, by name, each `account`, `any` or a list
    /// of allowed values.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub query: BTreeMap<String, GrantField>,
    /// The top-level fields a POST's JSON body may have, written as in `query`.
    /// At least one lists its allowed values.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub body: BTreeMap<String, GrantField>,
    /// Where the reply says when the venue computed it: `{ ms: <pointer> }` or
    /// `{ s: <pointer> }`, a JSON pointer to a Unix time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "AsOf")]
    pub as_of: Option<AsOf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum GrantMethod {
    #[serde(rename = "GET")]
    Get,
    #[serde(rename = "POST")]
    Post,
}

/// `account`: required, the account the host reads for. `any`: optional, any
/// value. A list: required, one of these.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum GrantField {
    Rule(FieldRule),
    OneOf(Vec<Value>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FieldRule {
    Account,
    Any,
}

/// A JSON pointer to a Unix time in milliseconds or seconds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AsOf {
    Ms(#[schemars(description = "The pointer to a time in milliseconds, such as `/time`.")] String),
    S(#[schemars(description = "The pointer to a time in seconds.")] String),
}

/// The account a reader call is for, compared as its chain compares addresses.
#[derive(Clone, Debug)]
pub(crate) struct Holder {
    pub address: String,
    pub evm: bool,
}

impl Holder {
    fn is(&self, text: &str) -> bool {
        if self.evm {
            self.address.eq_ignore_ascii_case(text)
        } else {
            self.address == text
        }
    }
}

/// A request as the egress sees it, before secrets are injected.
pub(crate) struct Asked<'a> {
    pub host: &'a str,
    pub method: &'a str,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub body: &'a [u8],
}

impl HttpGrant {
    /// What is wrong with the grant as declared, if anything.
    pub(crate) fn problem(&self) -> Option<String> {
        let at = format!("{} {}", self.host, self.path);
        if !self.path.starts_with('/') || self.path.contains(['?', '#', '%']) {
            return Some(format!("{at}: path is not a plain absolute path"));
        }
        let braces = |s: &str| s.contains(['{', '}']) && s != ACCOUNT && s != ANY;
        if self
            .path
            .split('/')
            .any(|s| s == "." || s == ".." || braces(s))
        {
            return Some(format!(
                "{at}: a path segment is a literal, {ACCOUNT} or {ANY}"
            ));
        }
        let fields = || self.query.values().chain(self.body.values());
        if fields().any(|field| match field {
            GrantField::OneOf(values) => {
                values.is_empty() || values.iter().any(|v| v.is_array() || v.is_object())
            }
            GrantField::Rule(_) => false,
        }) {
            return Some(format!("{at}: allowed values are a list of scalars"));
        }
        let operation = self
            .body
            .values()
            .any(|field| matches!(field, GrantField::OneOf(_)));
        match self.method {
            GrantMethod::Get if !self.body.is_empty() => {
                return Some(format!("{at}: a GET has no body"));
            }
            GrantMethod::Post if !operation => {
                return Some(format!(
                    "{at}: a POST names its operation: list the allowed values of a body field"
                ));
            }
            _ => {}
        }
        if let Some(AsOf::Ms(pointer) | AsOf::S(pointer)) = &self.as_of
            && !pointer.starts_with('/')
        {
            return Some(format!("{at}: as_of is not a JSON pointer"));
        }
        None
    }

    /// Whether this grant covers the request, for `holder`. One that names
    /// the account covers nothing without a holder.
    pub(crate) fn covers(&self, asked: &Asked<'_>, holder: Option<&Holder>) -> bool {
        let method = match self.method {
            GrantMethod::Get => "GET",
            GrantMethod::Post => "POST",
        };
        self.host == asked.host
            && method == asked.method
            && self.path_covers(asked.path, holder)
            && Self::covered(&self.query, Self::query_fields(asked.query), holder)
            && match self.method {
                GrantMethod::Get => asked.body.is_empty(),
                GrantMethod::Post => {
                    Self::covered(&self.body, Self::body_fields(asked.body), holder)
                }
            }
    }

    fn path_covers(&self, path: &str, holder: Option<&Holder>) -> bool {
        let identifier = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        };
        let (mut ours, mut theirs) = (self.path.split('/'), path.split('/'));
        loop {
            let fits = match (ours.next(), theirs.next()) {
                (None, None) => return true,
                (Some(ACCOUNT), Some(s)) => holder.is_some_and(|h| h.is(s)),
                (Some(ANY), Some(s)) => identifier(s),
                (Some(a), Some(b)) => a == b,
                _ => false,
            };
            if !fits {
                return false;
            }
        }
    }

    /// Every sent field is named and allowed, and every required one is sent.
    fn covered(
        rules: &BTreeMap<String, GrantField>,
        sent: Option<BTreeMap<String, Value>>,
        holder: Option<&Holder>,
    ) -> bool {
        let Some(sent) = sent else { return false };
        sent.keys().all(|name| rules.contains_key(name))
            && rules.iter().all(|(name, rule)| {
                let value = sent.get(name);
                match rule {
                    GrantField::Rule(FieldRule::Any) => true,
                    GrantField::Rule(FieldRule::Account) => value
                        .and_then(Value::as_str)
                        .is_some_and(|text| holder.is_some_and(|h| h.is(text))),
                    GrantField::OneOf(values) => value.is_some_and(|v| values.contains(v)),
                }
            })
    }

    /// The decoded query; `None` when a name repeats.
    fn query_fields(query: Option<&str>) -> Option<BTreeMap<String, Value>> {
        let mut out = BTreeMap::new();
        for (name, value) in form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
            let value = Value::String(value.into_owned());
            if out.insert(name.into_owned(), value).is_some() {
                return None;
            }
        }
        Some(out)
    }

    /// The body's top-level fields; `None` when it is not one JSON object or
    /// a name repeats, which servers may read either way.
    fn body_fields(body: &[u8]) -> Option<BTreeMap<String, Value>> {
        serde_json::from_slice::<Unique>(body).ok().map(|u| u.0)
    }

    /// The venue's own time for this reply, in Unix milliseconds.
    pub(crate) fn venue_time(&self, body: &[u8]) -> Option<u64> {
        let (pointer, scale) = match self.as_of.as_ref()? {
            AsOf::Ms(pointer) => (pointer, 1),
            AsOf::S(pointer) => (pointer, 1000),
        };
        let json: Value = serde_json::from_slice(body).ok()?;
        let value = json.pointer(pointer)?;
        let time = value.as_u64().or_else(|| value.as_str()?.parse().ok())?;
        time.checked_mul(scale)
    }
}

/// A JSON object whose names do not repeat.
struct Unique(BTreeMap<String, Value>);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object without repeated names")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Unique, A::Error> {
                let mut out = BTreeMap::new();
                while let Some((name, value)) = map.next_entry::<String, Value>()? {
                    if out.insert(name, value).is_some() {
                        return Err(serde::de::Error::custom("a repeated name"));
                    }
                }
                Ok(Unique(out))
            }
        }
        deserializer.deserialize_map(Fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WALLET: &str = "0xAbC0000000000000000000000000000000000001";

    fn grant(value: Value) -> HttpGrant {
        let grant: HttpGrant = serde_json::from_value(value).unwrap();
        assert_eq!(grant.problem(), None);
        grant
    }

    fn holder(evm: bool) -> Holder {
        Holder {
            address: WALLET.into(),
            evm,
        }
    }

    fn post(body: &str) -> bool {
        let grant = grant(json!({
            "host": "api.venue.test", "method": "POST", "path": "/info",
            "body": {"type": ["clearinghouseState", "openOrders"], "user": "account", "dex": "any"},
        }));
        grant.covers(
            &Asked {
                host: "api.venue.test",
                method: "POST",
                path: "/info",
                query: None,
                body: body.as_bytes(),
            },
            Some(&holder(true)),
        )
    }

    #[test]
    fn a_post_is_held_to_its_operation_and_account() {
        let user = WALLET.to_lowercase();
        assert!(post(&format!(
            r#"{{"type":"clearinghouseState","user":"{user}"}}"#
        )));
        assert!(post(&format!(
            r#"{{"type":"openOrders","user":"{user}","dex":""}}"#
        )));
        for refused in [
            format!(r#"{{"type":"order","user":"{user}"}}"#),
            r#"{"type":"clearinghouseState","user":"0x02"}"#.into(),
            r#"{"type":"clearinghouseState"}"#.into(),
            format!(r#"{{"user":"{user}"}}"#),
            format!(r#"{{"type":"clearinghouseState","user":"{user}","action":{{}}}}"#),
            format!(r#"{{"type":"clearinghouseState","type":"order","user":"{user}"}}"#),
            format!(r#"[{{"type":"clearinghouseState","user":"{user}"}}]"#),
            String::new(),
        ] {
            assert!(!post(&refused), "{refused}");
        }
    }

    #[test]
    fn a_get_is_held_to_its_path_and_query() {
        let grant = grant(json!({
            "host": "api.venue.test", "method": "GET", "path": "/m/{any}/u/{account}",
            "query": {"env": ["main"], "limit": "any"},
        }));
        let covers = |path: String, query: Option<&str>, holder: Option<&Holder>| {
            let asked = Asked {
                host: "api.venue.test",
                method: "GET",
                path: &path,
                query,
                body: b"",
            };
            grant.covers(&asked, holder)
        };
        let evm = holder(true);
        let ok = || format!("/m/7u-x_1/u/{}", WALLET.to_lowercase());
        assert!(covers(ok(), Some("env=main"), Some(&evm)));
        assert!(covers(ok(), Some("limit=5&env=main"), Some(&evm)));
        // Solana addresses compare exactly; confirm has no account.
        assert!(!covers(ok(), Some("env=main"), Some(&holder(false))));
        assert!(!covers(ok(), Some("env=main"), None));
        for query in [
            None,
            Some("env=main&env=dev"),
            Some("env=main&x=1"),
            Some("env=dev"),
        ] {
            assert!(!covers(ok(), query, Some(&evm)), "{query:?}");
        }
        for path in [
            format!("/m/../u/{WALLET}"),
            format!("/m/a%2Fb/u/{WALLET}"),
            format!("/m/a/u/{WALLET}/withdraw"),
            "/m/a/u/0x02".into(),
        ] {
            assert!(
                !covers(path.clone(), Some("env=main"), Some(&evm)),
                "{path}"
            );
        }
    }

    #[test]
    fn a_grant_that_names_no_operation_is_refused() {
        let problem = |value: Value| {
            serde_json::from_value::<HttpGrant>(value)
                .unwrap()
                .problem()
        };
        let base =
            json!({"host": "h", "method": "POST", "path": "/info", "body": {"user": "account"}});
        assert!(problem(base).unwrap().contains("operation"));
        let base = json!({"host": "h", "method": "GET", "path": "/v1/{user}"});
        assert!(problem(base).unwrap().contains("segment"));
        let base = json!({"host": "h", "method": "GET", "path": "/", "body": {"a": "any"}});
        assert!(problem(base).unwrap().contains("no body"));
        let base = json!({"host": "h", "method": "GET", "path": "/", "query": {"a": []}});
        assert!(problem(base).unwrap().contains("scalars"));
        let put = json!({"host": "h", "method": "PUT", "path": "/"});
        assert!(serde_json::from_value::<HttpGrant>(put).is_err());
    }

    #[test]
    fn the_venue_time_is_what_the_reply_says() {
        let mut grant = grant(json!({
            "host": "h", "method": "GET", "path": "/", "as_of": {"ms": "/time"},
        }));
        let reply = br#"{"time": 1766000000123, "at": "1766000000"}"#;
        assert_eq!(grant.venue_time(reply), Some(1_766_000_000_123));
        grant.as_of = Some(AsOf::S("/at".into()));
        assert_eq!(grant.venue_time(reply), Some(1_766_000_000_000));
        assert_eq!(grant.venue_time(b"[]"), None);
        grant.as_of = None;
        assert_eq!(grant.venue_time(reply), None);
    }
}
