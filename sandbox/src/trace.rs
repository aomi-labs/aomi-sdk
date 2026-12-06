//! The summary a 1.2 package sets with `trace.set` (CONTRACT.md §18), in the JSON form a
//! host stores. This crate only bounds and redacts it; resolving tokens and formatting is the
//! host's.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Tags kept; later ones are dropped.
pub const TAGS: usize = 8;
/// Details kept; later ones are dropped.
pub const DETAILS: usize = 16;
/// Every string is cut to this many bytes, at a character boundary.
pub const TEXT_BYTES: usize = 256;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<Tag>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<Detail>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Tag {
    Chain(String),
    Token(TokenRef),
    Quoted(Quoted),
    Text(TextTag),
    Market(MarketTag),
    Count(CountTag),
    Address(AddressTag),
    Status(State),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain: Option<String>,
    pub query: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Quoted {
    pub token: TokenRef,
    pub amount: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reported: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextTag {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarketTag {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CountTag {
    pub n: u64,
    pub noun: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddressTag {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain: Option<String>,
    pub address: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Pending,
    Open,
    Partial,
    Filled,
    Delivered,
    Canceled,
    Failed,
    Sandbox,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Detail {
    pub label: String,
    pub value: String,
}

/// Replaces every non-empty value in `secrets` with `[redacted]`, longest first so a value
/// inside another is never left half-shown.
pub fn redactor(mut secrets: Vec<String>) -> impl Fn(&str) -> String {
    secrets.retain(|value| !value.is_empty());
    secrets.sort_by_key(|value| std::cmp::Reverse(value.len()));
    move |text| {
        secrets.iter().fold(text.to_owned(), |text, value| {
            text.replace(value, "[redacted]")
        })
    }
}

impl Summary {
    /// Keeps the first [`TAGS`] tags and [`DETAILS`] details and passes every string
    /// through `clean` (the host's redaction), then cuts it to [`TEXT_BYTES`]. A number is
    /// never cut: a `quoted` tag whose amount is longer than that is dropped.
    pub fn bounded(mut self, clean: impl Fn(&str) -> String) -> Self {
        self.tags.truncate(TAGS);
        self.details.truncate(DETAILS);
        let cut = |text: &mut String| {
            let mut out = clean(text);
            out.truncate(out.floor_char_boundary(TEXT_BYTES));
            *text = out;
        };
        let cut_opt = |text: &mut Option<String>| text.iter_mut().for_each(cut);
        cut_opt(&mut self.glyph);
        for tag in &mut self.tags {
            match tag {
                Tag::Chain(chain) => cut(chain),
                Tag::Token(token) => token.bound(cut),
                Tag::Quoted(quoted) => {
                    quoted.token.bound(cut);
                    quoted.amount = clean(&quoted.amount);
                }
                Tag::Text(t) => {
                    cut_opt(&mut t.glyph);
                    cut(&mut t.text);
                }
                Tag::Market(m) => {
                    cut(&mut m.name);
                    cut_opt(&mut m.side);
                    cut_opt(&mut m.size);
                }
                Tag::Count(c) => cut(&mut c.noun),
                Tag::Address(a) => {
                    cut_opt(&mut a.chain);
                    cut(&mut a.address);
                }
                Tag::Status(_) => {}
            }
        }
        for detail in &mut self.details {
            cut(&mut detail.label);
            cut(&mut detail.value);
        }
        self.tags
            .retain(|tag| !matches!(tag, Tag::Quoted(q) if q.amount.len() > TEXT_BYTES));
        self
    }
}

impl TokenRef {
    fn bound(&mut self, cut: impl Fn(&mut String)) {
        self.chain.iter_mut().for_each(&cut);
        cut(&mut self.query);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_keeps_the_caps_and_cleans_every_string() {
        let long = "é".repeat(200);
        let summary = Summary {
            glyph: Some("vault".into()),
            tags: (0..10).map(|i| Tag::Chain(format!("c{i}"))).collect(),
            details: (0..20)
                .map(|i| Detail {
                    label: format!("secret {i}"),
                    value: long.clone(),
                })
                .collect(),
        }
        .bounded(|text| text.replace("secret", "[redacted]"));
        assert_eq!(summary.tags.len(), TAGS);
        assert_eq!(summary.details.len(), DETAILS);
        assert_eq!(summary.details[0].label, "[redacted] 0");
        assert_eq!(summary.details[0].value.len(), TEXT_BYTES);
        assert_eq!(summary.details[0].value.chars().count(), TEXT_BYTES / 2);
    }

    #[test]
    fn an_overlong_amount_drops_its_tag() {
        let quoted = |amount: String| {
            Tag::Quoted(Quoted {
                token: TokenRef {
                    chain: None,
                    query: "USDC".into(),
                },
                amount,
                reported: false,
            })
        };
        let summary = Summary {
            tags: vec![
                quoted("1".repeat(TEXT_BYTES + 1)),
                quoted("1".repeat(TEXT_BYTES)),
                Tag::Text(TextTag {
                    glyph: None,
                    text: "t".repeat(TEXT_BYTES + 1),
                }),
            ],
            ..Summary::default()
        }
        .bounded(str::to_owned);
        assert_eq!(summary.tags.len(), 2);
        assert_eq!(summary.tags[0], quoted("1".repeat(TEXT_BYTES)));
        assert!(matches!(&summary.tags[1], Tag::Text(t) if t.text.len() == TEXT_BYTES));
    }

    #[test]
    fn redactor_takes_the_longest_value_first() {
        let clean = redactor(vec![String::new(), "key".into(), "api-key-1".into()]);
        assert_eq!(clean("api-key-1 and key"), "[redacted] and [redacted]");
    }

    #[test]
    fn json_form() {
        let summary = Summary {
            glyph: None,
            tags: vec![
                Tag::Chain("base".into()),
                Tag::Quoted(Quoted {
                    token: TokenRef {
                        chain: None,
                        query: "WETH".into(),
                    },
                    amount: "0.0548".into(),
                    reported: false,
                }),
                Tag::Status(State::Filled),
            ],
            details: vec![Detail {
                label: "Route".into(),
                value: "Uniswap".into(),
            }],
        };
        let json = serde_json::json!({
            "tags": [
                {"chain": "base"},
                {"quoted": {"token": {"query": "WETH"}, "amount": "0.0548"}},
                {"status": "filled"}
            ],
            "details": [{"label": "Route", "value": "Uniswap"}]
        });
        assert_eq!(serde_json::to_value(&summary).unwrap(), json);
        assert_eq!(serde_json::from_value::<Summary>(json).unwrap(), summary);
    }
}
