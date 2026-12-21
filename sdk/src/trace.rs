//! The package's own description of a call for the person's trace (feature `trace`,
//! `aomi:package@1.2.0`, CONTRACT.md §18).
//!
//! ```rust,ignore
//! use aomi_sdk::{Outcome, Trace, trace::TokenRef};
//!
//! Outcome::data(&vaults).trace(
//!     Trace::new()
//!         .chain("base")
//!         .token("USDC")
//!         .text("Vaults")
//!         .detail("SparkLend", "$2.58B · Lending"),
//! );
//! Outcome::data(&quote).trace(Trace::new().quoted(TokenRef::on("base", "WETH"), "0.0548"));
//! ```
//!
//! A hint, not a result: the host resolves every token, chain and address itself (a
//! symbol shows a token mark only when the host vouches for it on that chain), sanitizes
//! and shortens every string, and keeps 8 tags and 16 details. It never shows amounts a
//! transaction moves, wallets or titles from a package: those are its own.

pub use crate::bindings::aomi::package::trace::{
    AddressTag as Address, MarketTag as Market, State, TokenRef,
};
use crate::bindings::aomi::package::trace::{CountTag, Detail, Quoted, Summary, Tag, TextTag};

/// A call's trace summary; set it with [`crate::Outcome::trace`].
#[derive(Clone, Debug)]
pub struct Trace(pub(crate) Summary);

impl Default for Trace {
    fn default() -> Self {
        Self::new()
    }
}

impl Trace {
    pub fn new() -> Self {
        Self(Summary {
            glyph: None,
            tags: Vec::new(),
            details: Vec::new(),
        })
    }

    /// The row's icon on a read: a name from the host's glyph list.
    pub fn glyph(mut self, glyph: impl Into<String>) -> Self {
        self.0.glyph = Some(glyph.into());
        self
    }

    /// A chain as the host names it (`"base"`, `"solana"`).
    pub fn chain(self, chain: impl Into<String>) -> Self {
        self.tag(Tag::Chain(chain.into()))
    }

    /// A token by symbol, address or mint: `"USDC"` or `TokenRef::on("base", "0x8335…")`.
    pub fn token(self, token: impl Into<TokenRef>) -> Self {
        self.tag(Tag::Token(token.into()))
    }

    /// An amount the venue quoted, as a decimal string; the host shows it as `≈`.
    pub fn quoted(self, token: impl Into<TokenRef>, amount: impl Into<String>) -> Self {
        self.amount(token.into(), amount.into(), false)
    }

    /// An amount the venue reports done (a fill), as a decimal string.
    pub fn reported(self, token: impl Into<TokenRef>, amount: impl Into<String>) -> Self {
        self.amount(token.into(), amount.into(), true)
    }

    pub fn text(self, text: impl Into<String>) -> Self {
        self.tag(Tag::Text(TextTag {
            glyph: None,
            text: text.into(),
        }))
    }

    /// Text with a glyph from the host's list.
    pub fn glyph_text(self, glyph: impl Into<String>, text: impl Into<String>) -> Self {
        self.tag(Tag::Text(TextTag {
            glyph: Some(glyph.into()),
            text: text.into(),
        }))
    }

    /// `"BTC/USDT"`, or `Market::new("BTC-USD perp").side("Long").size("0.01 @ 97,000")`.
    pub fn market(self, market: impl Into<Market>) -> Self {
        self.tag(Tag::Market(market.into()))
    }

    /// `count(12, "vaults")`.
    pub fn count(self, n: u64, noun: impl Into<String>) -> Self {
        self.tag(Tag::Count(CountTag {
            n,
            noun: noun.into(),
        }))
    }

    /// An address: `"0x…"` or `Address::on("base", "0x…")`.
    pub fn address(self, address: impl Into<Address>) -> Self {
        self.tag(Tag::Address(address.into()))
    }

    pub fn status(self, state: State) -> Self {
        self.tag(Tag::Status(state))
    }

    /// One line of the row's details.
    pub fn detail(mut self, label: impl Into<String>, value: impl Into<String>) -> Self {
        self.0.details.push(Detail {
            label: label.into(),
            value: value.into(),
        });
        self
    }

    fn amount(self, token: TokenRef, amount: String, reported: bool) -> Self {
        self.tag(Tag::Quoted(Quoted {
            token,
            amount,
            reported,
        }))
    }

    fn tag(mut self, tag: Tag) -> Self {
        self.0.tags.push(tag);
        self
    }
}

/// Hands the summary to the host: the `trace.set` import, natively the test's mock host.
pub(crate) fn emit(summary: &Summary) {
    #[cfg(target_arch = "wasm32")]
    crate::bindings::aomi::package::trace::set(summary);
    #[cfg(not(target_arch = "wasm32"))]
    crate::testing::host::trace(summary);
}

impl TokenRef {
    /// An instrument at a service. Its registry id and symbol must agree.
    /// This does not claim a token deployment on any chain.
    pub fn asset(id: &str, symbol: &str) -> Self {
        Self {
            chain: None,
            query: format!("asset:{id}:{symbol}"),
        }
    }

    pub fn on(chain: impl Into<String>, query: impl Into<String>) -> Self {
        Self {
            chain: Some(chain.into()),
            query: query.into(),
        }
    }
}

impl From<&str> for TokenRef {
    fn from(query: &str) -> Self {
        query.to_owned().into()
    }
}

impl From<String> for TokenRef {
    fn from(query: String) -> Self {
        Self { chain: None, query }
    }
}

impl Address {
    pub fn on(chain: impl Into<String>, address: impl Into<String>) -> Self {
        Self {
            chain: Some(chain.into()),
            address: address.into(),
        }
    }
}

impl From<&str> for Address {
    fn from(address: &str) -> Self {
        address.to_owned().into()
    }
}

impl From<String> for Address {
    fn from(address: String) -> Self {
        Self {
            chain: None,
            address,
        }
    }
}

impl Market {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            side: None,
            size: None,
        }
    }

    pub fn side(mut self, side: impl Into<String>) -> Self {
        self.side = Some(side.into());
        self
    }

    pub fn size(mut self, size: impl Into<String>) -> Self {
        self.size = Some(size.into());
        self
    }
}

impl From<&str> for Market {
    fn from(name: &str) -> Self {
        Self::new(name)
    }
}

impl From<String> for Market {
    fn from(name: String) -> Self {
        Self::new(name)
    }
}
