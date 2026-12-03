//! Titles and chips (sdk/wit/CONTRACT.md §17): the template language of
//! `[onchain.<label>.title]` and `[tools.<name>] title`, what each
//! placeholder may name, and the one rendering the host uses.
//!
//! A call's values are named the same way in both places: its inputs by
//! name (an unnamed one by position, a tuple or struct member as
//! `<arg>.<member>`), a read's or data tool's outputs as `result.<name>`
//! (`result.0` for an unnamed one). A name two values share is never shown.
//! A title shows a value only when its type says how:
//!
//! - an address or public key resolves, in order, to the person's wallet,
//!   a token the host vouches for, a contract some package's `[onchain]`
//!   names, or a short address; `{x.name}` is a vouched token's full name
//!   (else the short address);
//! - an integer only when bound to a token (`[onchain.<label>.amounts]`,
//!   `#[aomi(amount = "..")]`), in whole tokens;
//! - a tool's chain and wallet fields (`#[aomi(chain)]`, `#[aomi(wallet)]`),
//!   and `{chain}`, the call's chain.
//!
//! A title renders only when every value it names resolves: never a bare
//! base-unit amount, an unknown chain or text that is not an address where
//! an address goes. Nothing is read from a chain to render: every value
//! comes from the call.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};

use alloy_primitives::U256;
use aomi_sandbox::Family;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::onchain::is_address;
use crate::tool_schema::annotated;

/// The widest title: its characters, each placeholder counted as
/// [`PLACEHOLDER_WIDTH`].
pub const TITLE_MAX: usize = 48;

/// What a placeholder counts toward [`TITLE_MAX`], about a short value's
/// width.
pub const PLACEHOLDER_WIDTH: usize = 6;

/// The amount target that means the chain's native coin.
pub const NATIVE: &str = "native";

/// The `x-aomi` schema keyword a tool's fields carry (CONTRACT.md §17).
pub const X_AOMI: &str = "x-aomi";

/// The longest echo of a symbol the host does not know, in characters.
const ECHO_MAX: usize = 16;

/// What the host knows about the addresses, tokens and chains of a call.
/// `chain` is the chain as the call names it: the `[onchain]` chain name
/// (`base`, `solana`) for a contract call, the chain field's value as text
/// for a tool (`8453`, `base`), or the host's own chain of the call when a
/// tool has no chain field.
pub trait Lookup {
    /// The chain's display name (`Base`); `None` for a chain the host does
    /// not know, and a title naming it does not render.
    fn chain_name(&self, chain: &str) -> Option<String>;
    /// The person's wallet at `address`, by the name it shows (`Rabby`).
    fn wallet(&self, chain: &str, address: &str) -> Option<String>;
    /// The token the host vouches for at `address`.
    fn token(&self, chain: &str, address: &str) -> Option<Token>;
    /// The vouched token a tool names by `symbol`, with its address.
    fn token_by_symbol(&self, chain: &str, symbol: &str) -> Option<(String, Token)>;
    /// The chain's native coin.
    fn native(&self, chain: &str) -> Option<Token>;
    /// The name of the contract at `address` (`Aave pool`), from the
    /// `[onchain]` of the package the host settled owns it there: never a
    /// token entry's name, and `None` while two packages claim it.
    fn contract(&self, chain: &str, address: &str) -> Option<String>;
    /// The decimals of any token at `address`, vouched or not.
    fn decimals(&self, chain: &str, address: &str) -> Option<u8>;
}

/// A token's facts as the host vouches for them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Token {
    pub symbol: String,
    pub name: String,
    pub decimals: u8,
    /// The host's icon key for it, such as `token:usdc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// A call as a person sees it: its title, when a template renders, and its
/// chips.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Display {
    pub title: Option<String>,
    pub chips: Vec<Chip>,
}

/// One chip, from the call's typed values: amounts first, then amounts of
/// no token, tokens, contracts and wallets, each once. Every non-zero
/// amount the call holds is one; of addresses only what the host resolved:
/// never the call's own contract or account, nor an unknown address. The
/// host adds the chain.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Chip {
    /// An amount of a token: `address` is `None` for the native coin,
    /// `token` when the host vouches for it. `amount` is as shown (whole
    /// tokens, cut to six decimals, `all` for a uint's largest value), in
    /// base units when `decimals` is unknown. The exact quantity, wherever
    /// known: `units` in base units, `whole` in whole tokens (`12.5`).
    /// Equal amounts are one chip; `count` is how many values of the call
    /// hold it (two legs of 5 USDC: 2).
    Amount {
        chain: String,
        address: Option<String>,
        amount: String,
        units: Option<String>,
        whole: Option<String>,
        decimals: Option<u8>,
        token: Option<Token>,
        count: u32,
    },
    /// An amount whose token the call does not settle: its token value is
    /// no address or symbol the host knows, an index picks no listed token,
    /// or an array's elements have no token array as long. `amount` as the
    /// call holds it: base units (`units`) for an on-chain or `amount_raw`
    /// value, whole tokens (`whole`) for a tool's `amount`; `all` for a
    /// uint's largest value. `chain` is its token's chain, as for a
    /// settled amount (the chain field its token field names, else the
    /// tool's, else the call's); `None` when that chain is missing or
    /// unknown, never another in its place.
    Unbound {
        chain: Option<String>,
        amount: String,
        units: Option<String>,
        whole: Option<String>,
        count: u32,
    },
    /// A token the host vouches for.
    Token {
        chain: String,
        address: String,
        token: Token,
    },
    /// A contract some package names, other than the one called.
    Contract {
        chain: String,
        address: String,
        name: String,
    },
    /// The person's wallet.
    Wallet {
        chain: String,
        address: String,
        name: String,
    },
}

/// A value's type as a title sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Address,
    /// An unsigned integer up to `max` (`max` is "all").
    Uint {
        max: U256,
    },
    /// A signed integer: an index, never an amount.
    Int,
    /// A JSON number of a tool, which may have lost digits.
    Number,
    Text,
    Other,
}

/// What a value is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// Resolved: wallet, token, named contract, short address.
    Address,
    /// A tool's token: an address, a mint or a symbol, on the chain of the
    /// field `chain` names (or the call's).
    Token {
        chain: Option<Key>,
    },
    /// An amount of `token`, in base units when `raw`, else in whole
    /// tokens.
    Amount {
        token: Denom,
        raw: bool,
    },
    Chain,
    Wallet,
}

/// The token an amount is of, as its binding was resolved when checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Denom {
    /// The chain's native coin, [`NATIVE`].
    Native,
    /// The token at another value of the call: an address or mint (a
    /// tool's token field: also a symbol), element by element when both are
    /// an array's elements.
    Value(Key),
    /// The contract's `tokens`, element by element: `tokens[]`.
    Listed,
    /// The listed token an integer value picks: `tokens[i]`.
    ListedAt(Key),
}

/// One step of a key's path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// An argument, member, account field or tool property by its name (an
    /// unnamed one by its position, `0`): an entry of an object, never an
    /// element of an array.
    Name(String),
    /// Each element of an array, `[]`.
    Each,
}

/// Where a value is: an input by its path (`asset`, `order.maker`, `0`,
/// `swaps[].amount`), or an output (`result.<path>`). The path is typed, so
/// a name never selects an array's element and an array's elements are
/// below the array: [`Key::parse`] is the one reading of an on-chain key's
/// text, [`Key::tool`] of a tool's (a property's name, literally).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub output: bool,
    pub path: Vec<Step>,
}

impl Key {
    /// The inputs (or outputs) themselves, which every key is below.
    pub(crate) fn root(output: bool) -> Self {
        Self {
            output,
            path: Vec::new(),
        }
    }

    /// The input `name`, one name.
    pub(crate) fn input(name: impl Into<String>) -> Self {
        Self::root(false).join(&name.into())
    }

    /// An on-chain key as titles and bindings write it: `result.<path>` an
    /// output, else an input; names joined by `.`, an array's elements
    /// `[]` after its name. `None` for other text (`tokens[i]`, `a..b`).
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (output, path) = match text.strip_prefix("result.") {
            Some(path) => (true, path),
            None => (false, text),
        };
        let mut key = Self::root(output);
        for part in path.split('.') {
            let (name, each) = match part.strip_suffix("[]") {
                Some(name) => (name, true),
                None => (part, false),
            };
            if name.is_empty() || name.contains(['[', ']']) {
                return None;
            }
            key = key.join(name);
            if each {
                key.path.push(Step::Each);
            }
        }
        Some(key)
    }

    /// A tool's field: `result.<property>` an output, else the input
    /// property of that name, each literally one name.
    pub(crate) fn tool(text: &str) -> Self {
        match text.strip_prefix("result.") {
            Some(name) => Self::root(true).join(name),
            None => Self::input(text),
        }
    }

    /// This key or one below it: `a.b` and `a[]` are within `a`.
    fn within(&self, other: &Key) -> bool {
        self.output == other.output && self.path.starts_with(&other.path)
    }

    /// The key below this one by `name`.
    pub(crate) fn join(&self, name: &str) -> Self {
        let mut key = self.clone();
        key.path.push(Step::Name(name.to_owned()));
        key
    }

    /// This array's elements: `name[]`.
    pub(crate) fn each(&self) -> Self {
        let mut key = self.clone();
        key.path.push(Step::Each);
        key
    }

    /// An array's element, or below one.
    pub(crate) fn in_array(&self) -> bool {
        self.path.contains(&Step::Each)
    }

    /// The array this key is in an element of: the key before its `[]`.
    fn array(&self) -> Option<Key> {
        let at = self.path.iter().position(|s| *s == Step::Each)?;
        Some(Self {
            output: self.output,
            path: self.path[..at].to_vec(),
        })
    }

    /// One name: a top-level argument, account or output.
    fn top(&self) -> bool {
        matches!(self.path.as_slice(), [Step::Name(_)])
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.output {
            f.write_str("result")?;
        }
        for (i, step) in self.path.iter().enumerate() {
            match step {
                Step::Name(name) if i == 0 && !self.output => f.write_str(name)?,
                Step::Name(name) => write!(f, ".{name}")?,
                Step::Each => f.write_str("[]")?,
            }
        }
        Ok(())
    }
}

/// One value a template may name.
#[derive(Clone, Debug)]
pub(crate) struct Slot {
    pub key: Key,
    /// The type as declared, for messages.
    pub declared: String,
    pub kind: Kind,
    pub role: Option<Role>,
    /// Declared `address`, `pubkey` or `publicKey` itself, not through an
    /// alias, a wrapper or an account: what a 1.0 title showed.
    pub plain: bool,
    /// The fixed length of the array it is in an element of (`uint256[3]`,
    /// `[u64; 3]`); `None` for a dynamic one or none.
    pub len: Option<usize>,
}

/// The values of one function, instruction, account or tool.
#[derive(Clone, Debug, Default)]
pub(crate) struct Fields {
    pub slots: Vec<Slot>,
    /// `result.*` exists: a read, an account or a tool that returns data.
    pub outputs: bool,
    /// Keys two values share (two arguments, or an argument and an
    /// account), and everything below them: never shown.
    pub ambiguous: Vec<Key>,
    /// A tool: `{chain}` is its chain field, and a key is a property's
    /// name ([`Key::tool`]).
    pub tool: bool,
    /// The names of all its top-level values (arguments, accounts,
    /// outputs), shown or not: a binding's `tokens[..]` names the
    /// contract's list only where none of them is `tokens`.
    pub roots: BTreeSet<String>,
    /// How many tokens its contract lists (`tokens`); 0 for none.
    pub listed: usize,
}

impl Fields {
    /// The key `text` names: a tool's property, else an on-chain key.
    pub(crate) fn key(&self, text: &str) -> Option<Key> {
        match self.tool {
            true => Some(Key::tool(text)),
            false => Key::parse(text),
        }
    }

    /// The value `text` names ([`Fields::key`]).
    pub(crate) fn slot(&self, text: &str) -> Option<&Slot> {
        self.find(&self.key(text)?).map(|i| &self.slots[i])
    }

    fn find(&self, key: &Key) -> Option<usize> {
        self.slots.iter().position(|s| s.key == *key)
    }

    /// Adds a value, unless an ambiguous key covers it.
    pub(crate) fn push(&mut self, slot: Slot) {
        if !self.is_ambiguous(&slot.key) {
            self.slots.push(slot);
        }
    }

    /// Marks `key` ambiguous, with every value at or below it.
    pub(crate) fn ambiguous(&mut self, key: Key) {
        self.slots.retain(|s| !s.key.within(&key));
        if !self.ambiguous.contains(&key) {
            self.ambiguous.push(key);
        }
    }

    fn is_ambiguous(&self, key: &Key) -> bool {
        self.ambiguous.iter().any(|a| key.within(a))
    }

    /// The tool's chain fields, the ones `#[aomi(chain)]` marks.
    fn chain_slots(&self) -> impl Iterator<Item = &Slot> {
        (self.slots.iter()).filter(|s| s.role == Some(Role::Chain) && !s.key.output && s.key.top())
    }

    /// The tool's one chain field; `None` without one or with two.
    fn chain_slot(&self) -> Option<&Slot> {
        let mut chains = self.chain_slots();
        chains.next().filter(|_| chains.next().is_none())
    }

    /// Binds integer `key` to the token at `target`: `[onchain.<label>.amounts]`.
    /// A single integer to [`NATIVE`], an address value, or
    /// `tokens[<integer value>]` (the listed token it indexes); an array's
    /// elements (`amounts[]`, `swaps[].amount`) element by element to an
    /// array of addresses (`coins[]`, `swaps[].token`) or `tokens[]`, two
    /// fixed lengths equal. `tokens[..]` is the contract's list only where
    /// no value of the call is named `tokens`; else it is that value.
    /// Returns whether it applies here: both exist, unambiguous, with those
    /// types.
    pub(crate) fn bind(&mut self, key: &str, target: &str) -> bool {
        let Some(at) = Key::parse(key).and_then(|key| self.find(&key)) else {
            return false;
        };
        let amount = &self.slots[at];
        if !matches!(amount.kind, Kind::Uint { .. }) {
            return false;
        }
        let (elements, len) = (amount.key.in_array(), amount.len);
        let pairs = |other: Option<usize>| !matches!((len, other), (Some(a), Some(b)) if a != b);
        let listed = (self.listed > 0 && !self.roots.contains("tokens"))
            .then(|| target.strip_prefix("tokens[")?.strip_suffix(']'))
            .flatten();
        let token = match listed {
            _ if target == NATIVE => (!elements).then_some(Denom::Native),
            Some("") => (elements && pairs(Some(self.listed))).then_some(Denom::Listed),
            Some(index) => (self.slot(index))
                .filter(|i| matches!(i.kind, Kind::Uint { .. } | Kind::Int))
                .filter(|i| !elements && !i.key.in_array())
                .map(|i| Denom::ListedAt(i.key.clone())),
            None => (self.slot(target))
                .filter(|t| t.kind == Kind::Address && t.key.in_array() == elements && pairs(t.len))
                .map(|t| Denom::Value(t.key.clone())),
        };
        let Some(token) = token else {
            return false;
        };
        self.slots[at].role = Some(Role::Amount { token, raw: true });
        true
    }

    /// The slots of a tool's JSON Schema: its top-level properties as
    /// inputs, typed by their `x-aomi`, and, unless the tool `writes`, the
    /// properties of the object schema under the root's `x-aomi.result` as
    /// `result.*`. Every `x-aomi` is checked: its form, the field it names
    /// and the type it goes on. A property with a dot in its name is no
    /// value: a path would read it as nested.
    pub(crate) fn of_tool(schema: &Value, writes: bool) -> Result<Self, String> {
        let object = |r: &Value| r["type"] == "object" && r["properties"].is_object();
        let result = match schema.get(X_AOMI) {
            None => None,
            Some(Value::Object(meta))
                if meta.len() == 1 && meta.get("result").is_some_and(object) =>
            {
                meta.get("result")
            }
            Some(_) => {
                return Err(format!(
                    "the root {X_AOMI} holds only the result schema: {{\"result\": {{\"type\": \"object\", \"properties\": {{..}}}}}}"
                ));
            }
        };
        let mut fields = Fields {
            tool: true,
            outputs: result.is_some() && !writes,
            ..Fields::default()
        };
        for (output, at) in [(false, schema), (true, result.unwrap_or(&Value::Null))] {
            let prefix = if output { "result." } else { "" };
            for (name, property) in at["properties"].as_object().into_iter().flatten() {
                let role = (property.get(X_AOMI).map(tool_role).transpose())
                    .map_err(|e| format!("field {name}: {X_AOMI} {e}"))?;
                if name.contains('.') {
                    if role.is_some() {
                        return Err(format!(
                            "field {name}: a field with a dot in its name carries no {X_AOMI}"
                        ));
                    }
                    continue;
                }
                let (declared, kind) = json_kind(property);
                fields.slots.push(Slot {
                    key: Key::root(output).join(name),
                    declared,
                    kind,
                    role,
                    plain: false,
                    len: None,
                });
            }
            // Only the root (its result schema) and its top-level fields
            // carry it.
            let mut rest = at.clone();
            if let Some(rest) = rest.as_object_mut() {
                rest.remove(X_AOMI);
            }
            for property in (rest.get_mut("properties").and_then(Value::as_object_mut))
                .into_iter()
                .flat_map(|p| p.values_mut())
            {
                property.as_object_mut().map(|p| p.remove(X_AOMI));
            }
            if let Some(nested) = annotated(&rest, prefix.trim_end_matches('.')) {
                return Err(format!(
                    "{X_AOMI} at {nested}: only the tool's top-level fields and result fields carry it"
                ));
            }
        }
        for slot in &fields.slots {
            fields
                .check_role(slot)
                .map_err(|e| format!("field {}: {e}", slot.key))?;
        }
        if writes {
            fields.slots.retain(|s| !s.key.output);
        }
        Ok(fields)
    }

    /// A tool field's `x-aomi` against its type and the field it names.
    fn check_role(&self, slot: &Slot) -> Result<(), String> {
        // A result field may name an input or another result field; an input
        // only an input.
        let named = |target: &Key| {
            let found = (self.find(target).map(|i| &self.slots[i]))
                .filter(|t| slot.key.output || !t.key.output);
            found.ok_or_else(|| format!("{target} is not a field it can name"))
        };
        // What names no chain field takes the tool's one, if it has one.
        let one_chain = || match self.chain_slots().nth(1) {
            None => Ok(()),
            Some(_) => Err("names no chain, and the tool has two chain fields".to_owned()),
        };
        let text = slot.kind == Kind::Text;
        match &slot.role {
            None | Some(Role::Address) => Ok(()),
            Some(Role::Chain) if text || matches!(slot.kind, Kind::Uint { .. }) => Ok(()),
            Some(Role::Wallet) | Some(Role::Token { .. }) if !text => Err(format!(
                "a token or wallet is a string, not {}",
                slot.declared
            )),
            Some(Role::Wallet) | Some(Role::Token { chain: None }) => one_chain(),
            Some(Role::Token { chain: Some(chain) }) => match named(chain)?.role {
                Some(Role::Chain) => Ok(()),
                _ => Err(format!("its chain {chain} is not a chain field")),
            },
            Some(Role::Amount { token, .. }) => {
                if !matches!(slot.kind, Kind::Uint { .. } | Kind::Text) {
                    return Err(format!(
                        "an amount is an integer or a string (a JSON number loses digits), not {}",
                        slot.declared
                    ));
                }
                match token {
                    Denom::Native => one_chain(),
                    Denom::Value(token) => match named(token)?.role {
                        Some(Role::Token { .. }) => Ok(()),
                        _ => Err(format!("its token {token} is not a token field")),
                    },
                    Denom::Listed | Denom::ListedAt(_) => Err("a tool lists no tokens".into()),
                }
            }
            Some(Role::Chain) => Err(format!(
                "a chain is a string or an integer, not {}",
                slot.declared
            )),
        }
    }
}

/// The `x-aomi` of a tool field: `"chain"`, `"wallet"`, `"token"`,
/// `{"token": "<chain field>"}`, `{"amount": "<token field>"}` (whole
/// tokens) or `{"amount_raw": "<token field>"}` (base units).
fn tool_role(meta: &Value) -> Result<Role, String> {
    let form = "is \"chain\", \"wallet\", \"token\", {\"token\": \"<chain field>\"}, {\"amount\": \"<token field>\"} or {\"amount_raw\": \"<token field>\"}";
    match meta {
        Value::String(word) => match word.as_str() {
            "chain" => Ok(Role::Chain),
            "wallet" => Ok(Role::Wallet),
            "token" => Ok(Role::Token { chain: None }),
            _ => Err(form.into()),
        },
        Value::Object(map) if map.len() == 1 => {
            let Some((key, Some(value))) = map.iter().next().map(|(k, v)| (k, v.as_str())) else {
                return Err(form.into());
            };
            match key.as_str() {
                "token" => Ok(Role::Token {
                    chain: Some(Key::tool(value)),
                }),
                "amount" | "amount_raw" => Ok(Role::Amount {
                    token: match value {
                        NATIVE => Denom::Native,
                        token => Denom::Value(Key::tool(token)),
                    },
                    raw: key == "amount_raw",
                }),
                _ => Err(form.into()),
            }
        }
        _ => Err(form.into()),
    }
}

/// A JSON Schema property's declared type and kind (`null` aside).
fn json_kind(property: &Value) -> (String, Kind) {
    let ty = match &property["type"] {
        Value::String(ty) => Some(ty.as_str()),
        Value::Array(types) => types
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null"),
        _ => None,
    };
    let kind = match ty {
        Some("string") => Kind::Text,
        Some("integer") => Kind::Uint { max: U256::MAX },
        Some("number") => Kind::Number,
        _ => Kind::Other,
    };
    (ty.unwrap_or("a schema").to_owned(), kind)
}

/// The title grammar a release's engine gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Grammar {
    /// `aomi:package` 1.0, kept for its releases: write titles only, at
    /// most [`TITLE_MAX`] characters as written, words before the first
    /// `{`, each placeholder an address argument.
    V1_0,
    /// 1.1 (CONTRACT.md §17).
    V1_1,
}

/// One part of a compiled title.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    /// A value; `name` for `{x.name}`, a token's full name.
    Value {
        key: Key,
        name: bool,
    },
    Chain,
}

/// A title checked against the values it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Template {
    parts: Vec<Part>,
}

impl Template {
    /// Checks `text` under `grammar` against the values of `fields`.
    pub(crate) fn compile(text: &str, fields: &Fields, grammar: Grammar) -> Result<Self, String> {
        match grammar {
            Grammar::V1_0 => Self::compile_1_0(text, fields),
            Grammar::V1_1 => Self::compile_1_1(text, fields),
        }
    }

    /// A title a release stored, to render: under 1.1, else as 1.0
    /// accepted it. The descriptor does not keep its release's engine, and
    /// a title compiles at render as it did at publish. A 1.0 title that
    /// does not show as written (1.0 refused only line feeds) still opens,
    /// but renders no heading.
    pub(crate) fn stored(text: &str, fields: &Fields) -> Option<Self> {
        (Self::compile(text, fields, Grammar::V1_1))
            .or_else(|_| Self::compile(text, fields, Grammar::V1_0))
            .ok()
            .filter(|_| visible(text))
    }

    /// A few words on one line that start with a letter or digit, without
    /// invisible characters, each placeholder naming a value a title can
    /// show, at most [`TITLE_MAX`] wide with each placeholder as
    /// [`PLACEHOLDER_WIDTH`].
    fn compile_1_1(text: &str, fields: &Fields) -> Result<Self, String> {
        if !text.starts_with(char::is_alphanumeric) || text.trim_end() != text || !visible(text) {
            return Err(format!(
                "a few words on one line that start with a word, at most {TITLE_MAX} wide, without control or invisible characters"
            ));
        }
        let mut parts = Vec::new();
        let mut rest = text;
        while let Some(open) = rest.find(['{', '}']) {
            if rest[open..].starts_with('}') {
                return Err("a } has no {".into());
            }
            let close = (rest[open..].find('}')).ok_or("a { is not closed")?;
            let name = &rest[open + 1..open + close];
            if open > 0 {
                parts.push(Part::Text(rest[..open].to_owned()));
            }
            parts.push(placeholder(name, fields).map_err(|e| format!("{{{name}}} {e}"))?);
            rest = &rest[open + close + 1..];
        }
        if !rest.is_empty() {
            parts.push(Part::Text(rest.to_owned()));
        }
        let width: usize = (parts.iter())
            .map(|part| match part {
                Part::Text(text) => text.chars().count(),
                _ => PLACEHOLDER_WIDTH,
            })
            .sum();
        if width > TITLE_MAX {
            return Err(format!(
                "{width} wide, each placeholder counted as {PLACEHOLDER_WIDTH}; at most {TITLE_MAX}"
            ));
        }
        Ok(Self { parts })
    }

    /// The 1.0 rule, as `aomi:package` 1.0 checked a write title: each
    /// placeholder an argument by name, or an unnamed one by a number
    /// (`{0}`, `{00}`), declared `address`, `pubkey` or `publicKey` itself.
    fn compile_1_0(text: &str, fields: &Fields) -> Result<Self, String> {
        let words = text.split('{').next().unwrap_or_default().trim();
        if words.is_empty() || text.contains('\n') || text.chars().count() > TITLE_MAX {
            return Err(format!(
                "a few words on one line, at most {TITLE_MAX} characters, that start with a word"
            ));
        }
        let mut parts = Vec::new();
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let close = (rest[open..].find('}')).ok_or("a { is not closed")?;
            let name = &rest[open + 1..open + close];
            if name.is_empty() || name.contains('{') {
                return Err(format!("{{{name}}} names no argument"));
            }
            let key = match name.parse::<usize>() {
                Ok(i) if fields.find(&Key::input(name)).is_none() => Key::input(i.to_string()),
                _ => Key::input(name),
            };
            let argument = (fields.find(&key).map(|i| &fields.slots[i])).filter(|s| s.plain);
            if argument.is_none() {
                return Err(format!(
                    "{{{name}}} is not an address argument; titles that show more need engine \"^1.1\""
                ));
            }
            if open > 0 {
                parts.push(Part::Text(rest[..open].to_owned()));
            }
            parts.push(Part::Value { key, name: false });
            rest = &rest[open + close + 1..];
        }
        if rest.contains('}') {
            return Err("a } has no {".into());
        }
        if !rest.is_empty() {
            parts.push(Part::Text(rest.to_owned()));
        }
        Ok(Self { parts })
    }

    /// The title with each placeholder shown; `None` when a value it names
    /// is missing, does not resolve or shows as nothing.
    pub(crate) fn render(&self, call: &Call) -> Option<String> {
        let mut title = String::new();
        for part in &self.parts {
            let shown = match part {
                Part::Text(text) => {
                    title += text;
                    continue;
                }
                Part::Chain => call.lookup.chain_name(&call.chain_of(None)?)?,
                Part::Value { key, name } => call.show(call.fields.find(key)?, *name)?,
            };
            if shown.trim().is_empty() {
                return None;
            }
            title += &shown;
        }
        Some(title)
    }
}

/// How a Solana instruction's account is declared among its values.
pub(crate) const ACCOUNT: &str = "account";

/// What placeholder `name` shows.
fn placeholder(name: &str, fields: &Fields) -> Result<Part, String> {
    if name.is_empty() || name.contains('{') {
        return Err("names nothing".into());
    }
    if name == "chain" {
        let key = Key::input("chain");
        let chain_field = fields.chain_slot().is_some_and(|s| s.key == key);
        if (fields.find(&key).is_some() || fields.is_ambiguous(&key)) && !chain_field {
            return Err("is both the call's chain and one of its values".into());
        }
        if fields.tool && fields.chain_slot().is_none() {
            return Err(match fields.chain_slots().next() {
                None => "needs a field marked #[aomi(chain)]".into(),
                Some(_) => "names no one chain: the tool has two chain fields".into(),
            });
        }
        return Ok(Part::Chain);
    }
    let unknown = || "is not one of its values".to_owned();
    let (key, full) = match (fields.slot(name), name.strip_suffix(".name")) {
        (None, Some(path)) if !fields.key(name).is_some_and(|k| fields.is_ambiguous(&k)) => {
            (fields.key(path).ok_or_else(unknown)?, true)
        }
        _ => (fields.key(name).ok_or_else(unknown)?, false),
    };
    if fields.is_ambiguous(&key) {
        return Err("names two values (two arguments, or an argument and an account)".into());
    }
    if key.in_array() {
        return Err("names an array's elements; a title names one value".into());
    }
    if key.output && !fields.outputs {
        return Err("names an output; only reads have outputs (and tools that return data)".into());
    }
    let slot = (fields.find(&key).map(|i| &fields.slots[i])).ok_or_else(unknown)?;
    match (&slot.role, full) {
        (Some(Role::Address | Role::Token { .. }), _) => {}
        (_, true) => return Err(format!("is not a token: {key} is {}", slot.declared)),
        (Some(_), false) => {}
        (None, false) if matches!(slot.kind, Kind::Uint { .. } | Kind::Number) => {
            return Err(format!(
                "is a number bound to no token: bind it with [onchain.<label>.amounts] {key} = \"<token argument>\" or #[aomi(amount = \"<token field>\")]"
            ));
        }
        (None, false) => {
            return Err(format!(
                "is {}; a title shows addresses, tokens, amounts bound to a token, chains and wallets",
                slot.declared
            ));
        }
    }
    Ok(Part::Value { key, name: full })
}

/// One call to render: its values and what the host knows.
pub(crate) struct Call<'a> {
    pub fields: &'a Fields,
    /// The inputs by name; a tuple or struct as an object.
    pub inputs: &'a Value,
    pub outputs: Option<&'a Value>,
    /// The call's chain.
    pub chain: &'a str,
    /// The call's own addresses (the contract or program called, the
    /// account read): never chips.
    pub excluded: &'a [&'a str],
    /// The contract's `tokens` on the call's chain.
    pub listed: &'a [String],
    pub lookup: &'a dyn Lookup,
    /// Each slot's amounts (an array's: each non-zero element's), resolved
    /// once for title text and chips.
    amounts: Vec<OnceCell<Vec<Amount>>>,
}

/// What an address is to the person.
enum Seen {
    Wallet(String),
    Token(Token),
    Contract(String),
    Unknown,
}

/// An amount as its title text and chip show it.
struct Amount {
    /// The chain of its token, whether the token resolves or not: the
    /// chain field its token field names, else the tool's one, else the
    /// call's; `None` when that chain is missing or unknown.
    chain: Option<String>,
    /// Its token, when the call settles it on `chain`: the native coin (no
    /// address) or the token at an address, with what the host vouches for.
    token: Option<(Option<String>, Option<Token>)>,
    /// The call names its token on a known chain (a symbol the host may
    /// not know included): only then may a title show it.
    named: bool,
    shown: String,
    /// `shown` is in whole tokens: only such an amount goes in a title.
    scaled: bool,
    units: Option<String>,
    whole: Option<String>,
    decimals: Option<u8>,
}

impl Amount {
    fn chip(&self) -> Chip {
        let (amount, units, whole) = (self.shown.clone(), self.units.clone(), self.whole.clone());
        match (&self.chain, &self.token) {
            (Some(chain), Some((address, token))) => Chip::Amount {
                chain: chain.clone(),
                address: address.clone(),
                amount,
                units,
                whole,
                decimals: self.decimals,
                token: token.clone(),
                count: 1,
            },
            _ => Chip::Unbound {
                chain: self.chain.clone(),
                amount,
                units,
                whole,
                count: 1,
            },
        }
    }
}

/// The token of an amount: its address (`None` for the native coin) and
/// what the host vouches for.
type Denomination = (Option<String>, Option<Token>);

/// What an amount slot's elements share: its binding, the token value it
/// names (a tool's token field, an address argument) and that token's
/// chain, each found once.
struct Of<'s> {
    denom: &'s Denom,
    target: Option<&'s Slot>,
    chain: Option<String>,
}

impl<'a> Call<'a> {
    pub(crate) fn new(
        fields: &'a Fields,
        inputs: &'a Value,
        outputs: Option<&'a Value>,
        chain: &'a str,
        excluded: &'a [&'a str],
        listed: &'a [String],
        lookup: &'a dyn Lookup,
    ) -> Self {
        Self {
            fields,
            inputs,
            outputs,
            chain,
            excluded,
            listed,
            lookup,
            amounts: fields.slots.iter().map(|_| OnceCell::new()).collect(),
        }
    }

    /// The title, when `template` renders.
    pub(crate) fn title(&self, template: Option<&Template>) -> Option<String> {
        template?.render(self)
    }

    /// The title and chips, `template` when there is one.
    pub(crate) fn display(&self, template: Option<&Template>) -> Display {
        Display {
            title: self.title(template),
            chips: self.chips(),
        }
    }

    /// The value at `key`, at array element `element` for an array's
    /// elements: a name is an object's entry, `[]` that element. `null`
    /// and text of only spaces are no value.
    fn value(&self, key: &Key, element: Option<usize>) -> Option<&Value> {
        let mut at = match key.output {
            true => self.outputs?,
            false => self.inputs,
        };
        for step in &key.path {
            at = match step {
                Step::Name(name) => at.as_object()?.get(name)?,
                Step::Each => at.as_array()?.get(element?)?,
            };
        }
        let blank = at.as_str().is_some_and(|text| text.trim().is_empty());
        (!at.is_null() && !blank).then_some(at)
    }

    /// How many elements the array at `key` has.
    fn len(&self, key: &Key) -> Option<usize> {
        self.value(key, None)?.as_array().map(Vec::len)
    }

    /// The value at `key` (at `element`) as text: a string, or a JSON
    /// integer that survived parsing exactly.
    fn text_at(&self, key: &Key, element: Option<usize>) -> Option<String> {
        match self.value(key, element)? {
            Value::String(text) => Some(text.clone()),
            Value::Number(n) => n.as_u64().map(|n| n.to_string()),
            _ => None,
        }
    }

    fn text(&self, key: &Key) -> Option<String> {
        self.text_at(key, None)
    }

    /// The chain a tool's chain field `field` names; without one, the
    /// tool's one chain field's, or the call's when it has none. `None`
    /// when that field has no value or the host does not know the chain:
    /// never another chain in its place.
    fn chain_of(&self, field: Option<&Key>) -> Option<String> {
        let chain = match field {
            Some(field) => self.text(field)?,
            None if !self.fields.tool || self.fields.chain_slots().next().is_none() => {
                self.chain.to_owned()
            }
            None => self.text(&self.fields.chain_slot()?.key)?,
        };
        self.lookup.chain_name(&chain).map(|_| chain)
    }

    /// The chain of the value at `slot`: its token's chain field, or the
    /// tool's or call's.
    fn chain_at(&self, slot: &Slot) -> Option<String> {
        match &slot.role {
            Some(Role::Token { chain }) => self.chain_of(chain.as_ref()),
            _ => self.chain_of(None),
        }
    }

    /// What `address` on `chain` is to the person; `None` for text that is
    /// not an address.
    fn seen(&self, chain: &str, address: &str) -> Option<Seen> {
        if !looks_like_address(address) {
            return None;
        }
        let lookup = self.lookup;
        Some(if let Some(name) = lookup.wallet(chain, address) {
            Seen::Wallet(name)
        } else if let Some(token) = lookup.token(chain, address) {
            Seen::Token(token)
        } else if let Some(name) = lookup.contract(chain, address) {
            Seen::Contract(name)
        } else {
            Seen::Unknown
        })
    }

    /// An address as a title shows it; `full` for a vouched token's full
    /// name, else its short address.
    fn name_of(&self, chain: &str, address: &str, full: bool) -> Option<String> {
        match self.seen(chain, address)? {
            Seen::Token(token) if full => Some(token.name),
            Seen::Token(token) => Some(token.symbol),
            Seen::Wallet(name) | Seen::Contract(name) if !full => Some(name),
            _ => short_address(address),
        }
    }

    /// Slot `i` as title text.
    fn show(&self, i: usize, full: bool) -> Option<String> {
        let slot = &self.fields.slots[i];
        let text = || self.text(&slot.key);
        match slot.role.as_ref()? {
            Role::Address => self.name_of(&self.chain_at(slot)?, &text()?, full),
            Role::Token { .. } => {
                let (chain, text) = (self.chain_at(slot)?, text()?);
                if looks_like_address(&text) {
                    return self.name_of(&chain, &text, full);
                }
                Some(match self.lookup.token_by_symbol(&chain, &text) {
                    Some((_, token)) if full => token.name,
                    Some((_, token)) => token.symbol,
                    None => echo(&text),
                })
            }
            Role::Amount { .. } => match self.amounts(i) {
                [amount] if amount.scaled && amount.named => Some(amount.shown.clone()),
                _ => None,
            },
            Role::Chain => self.lookup.chain_name(&text()?),
            Role::Wallet => {
                let (chain, address) = (self.chain_at(slot)?, text()?);
                match self.lookup.wallet(&chain, &address) {
                    Some(name) if looks_like_address(&address) => Some(name),
                    _ => short_address(&address),
                }
            }
        }
    }

    /// The amounts at slot `i`, resolved once: one for a single value;
    /// for an array's elements each non-zero element's, of the token at the
    /// same position of an array as long, else of no token (shown, never
    /// left out). The token's value and chain are found once for all.
    fn amounts(&self, i: usize) -> &[Amount] {
        self.amounts[i].get_or_init(|| {
            let slot = &self.fields.slots[i];
            let Some(Role::Amount { token, raw }) = &slot.role else {
                return Vec::new();
            };
            let target = match token {
                Denom::Value(key) => self.fields.find(key).map(|t| &self.fields.slots[t]),
                _ => None,
            };
            let of = Of {
                denom: token,
                target,
                chain: match token {
                    Denom::Value(_) => target.and_then(|t| self.chain_at(t)),
                    _ => self.chain_of(None),
                },
            };
            let Some(array) = slot.key.array() else {
                return self
                    .amount(slot, &of, true, *raw, None)
                    .into_iter()
                    .collect();
            };
            let len = self.len(&array).unwrap_or_default();
            let paired = match token {
                Denom::Listed => self.listed.len() == len,
                Denom::Value(_) => {
                    (target.and_then(|t| t.key.array())).and_then(|a| self.len(&a)) == Some(len)
                }
                Denom::Native | Denom::ListedAt(_) => false,
            };
            (0..len)
                .filter_map(|e| self.amount(slot, &of, paired, *raw, Some(e)))
                .collect()
        })
    }

    /// The amount at `slot` (an array's `element`), of the token `of`
    /// names when the call settles it (`paired`: an array's elements have
    /// as many tokens): the native coin, the token at an address (by the
    /// host's token facts or decimals), or a symbol the host vouches for.
    /// Its chain is its token's, settled or not. Base units with unknown
    /// decimals stay unscaled; `units` and `whole` keep the exact quantity
    /// wherever it is known. `None` only for a value that is no amount, and
    /// an element that is zero.
    fn amount(
        &self,
        slot: &Slot,
        of: &Of,
        paired: bool,
        raw: bool,
        element: Option<usize>,
    ) -> Option<Amount> {
        let text = self.text_at(&slot.key, element)?;
        enum Quantity<'t> {
            Units(U256),
            Whole(&'t str, &'t str),
        }
        let quantity = match raw {
            true if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => {
                Quantity::Units(U256::from_str_radix(&text, 10).ok()?)
            }
            true => return None,
            false => {
                let (int, frac) = decimal(&text)?;
                Quantity::Whole(int, frac)
            }
        };
        let zero = match quantity {
            Quantity::Units(units) => units.is_zero(),
            Quantity::Whole(int, frac) => (int.bytes().chain(frac.bytes())).all(|b| b == b'0'),
        };
        if zero && element.is_some() {
            return None;
        }
        let chain = of.chain.as_deref().filter(|_| paired);
        let value = (of.target.filter(|_| paired)).and_then(|t| self.text_at(&t.key, element));
        let token =
            chain.and_then(|chain| self.denomination(of.denom, value.as_deref(), chain, element));
        let named = token.is_some() || (chain.is_some() && value.is_some());
        let decimals = match (&token, chain) {
            (Some((_, Some(facts))), _) => Some(facts.decimals),
            (Some((Some(address), None)), Some(chain)) => self.lookup.decimals(chain, address),
            _ => None,
        };
        let (shown, scaled, units, whole) = match quantity {
            Quantity::Units(units) => match (&slot.kind, decimals) {
                (Kind::Uint { max }, _) if units == *max => ("all".into(), true, None, None),
                (_, Some(decimals)) => {
                    let (int, frac) = split_units(units, decimals);
                    let whole = exact_digits(&int, &frac);
                    let shown = format_digits(&int, &frac);
                    (shown, true, Some(units.to_string()), Some(whole))
                }
                (_, None) => (units.to_string(), false, Some(units.to_string()), None),
            },
            Quantity::Whole(int, frac) => (
                format_digits(int, frac),
                true,
                decimals.and_then(|d| base_units(int, frac, d)),
                Some(exact_digits(int, frac)),
            ),
        };
        Some(Amount {
            chain: of.chain.clone(),
            token: token.map(|(address, facts)| (address.as_deref().map(canonical), facts)),
            named,
            shown,
            scaled,
            units,
            whole,
            decimals,
        })
    }

    /// The token `denom` names on `chain` for the amount at `element`, when
    /// the call settles it; `value` is the token value a [`Denom::Value`]
    /// names there.
    fn denomination(
        &self,
        denom: &Denom,
        value: Option<&str>,
        chain: &str,
        element: Option<usize>,
    ) -> Option<Denomination> {
        let listed = |i: usize| {
            let address = self.listed.get(i)?.clone();
            let facts = self.lookup.token(chain, &address);
            Some((Some(address), facts))
        };
        match denom {
            Denom::Native => Some((None, self.lookup.native(chain))),
            Denom::Listed => listed(element?),
            Denom::ListedAt(index) => listed(self.text(index)?.parse().ok()?),
            Denom::Value(_) => {
                let value = value?;
                if looks_like_address(value) {
                    return Some((Some(value.to_owned()), self.lookup.token(chain, value)));
                }
                let (address, facts) = self.lookup.token_by_symbol(chain, value)?;
                Some((Some(address), Some(facts)))
            }
        }
    }

    /// The chip of the address `address` on `chain`: a vouched token, a
    /// named contract or the person's wallet; none for the call's own
    /// addresses and unknown ones.
    fn address_chip(&self, chain: String, address: &str) -> Option<Chip> {
        if self.excluded.iter().any(|own| same_address(own, address)) {
            return None;
        }
        let seen = self.seen(&chain, address)?;
        let address = canonical(address);
        Some(match seen {
            Seen::Token(token) => Chip::Token {
                chain,
                address,
                token,
            },
            Seen::Contract(name) => Chip::Contract {
                chain,
                address,
                name,
            },
            Seen::Wallet(name) => Chip::Wallet {
                chain,
                address,
                name,
            },
            Seen::Unknown => return None,
        })
    }

    /// The chip of the value at `slot`, other than an amount.
    fn chip(&self, slot: &Slot) -> Option<Chip> {
        let chain = self.chain_at(slot)?;
        let text = self.text(&slot.key)?;
        match slot.role.as_ref()? {
            Role::Address => self.address_chip(chain, &text),
            Role::Token { .. } if looks_like_address(&text) => self.address_chip(chain, &text),
            Role::Token { .. } => {
                let (address, token) = self.lookup.token_by_symbol(&chain, &text)?;
                (!self.excluded.iter().any(|own| same_address(own, &address))).then(|| {
                    Chip::Token {
                        chain,
                        address: canonical(&address),
                        token,
                    }
                })
            }
            Role::Wallet if looks_like_address(&text) => {
                let name = self.lookup.wallet(&chain, &text)?;
                Some(Chip::Wallet {
                    chain,
                    address: canonical(&text),
                    name,
                })
            }
            _ => None,
        }
    }

    /// The chips of every typed value: amounts (each with how many values
    /// show it), amounts of no token, then tokens, contracts and wallets,
    /// each once (addresses compared as [`canonical`], amounts by their
    /// exact quantity); a token chip only when no amount is of it.
    fn chips(&self) -> Vec<Chip> {
        let mut chips: Vec<Chip> = Vec::new();
        let mut index: HashMap<Chip, usize> = HashMap::new();
        let mut amounts_of: HashSet<(String, String)> = HashSet::new();
        let amounts =
            (0..self.fields.slots.len()).flat_map(|i| self.amounts(i).iter().map(Amount::chip));
        for chip in amounts {
            if let Chip::Amount {
                chain,
                address: Some(address),
                ..
            } = &chip
            {
                amounts_of.insert((chain.clone(), address.clone()));
            }
            match index.get(&chip) {
                Some(&at) => match &mut chips[at] {
                    Chip::Amount { count, .. } | Chip::Unbound { count, .. } => *count += 1,
                    _ => {}
                },
                None => {
                    index.insert(chip.clone(), chips.len());
                    chips.push(chip);
                }
            }
        }
        for chip in (self.fields.slots.iter()).filter_map(|s| self.chip(s)) {
            let covered = match &chip {
                Chip::Token { chain, address, .. } => {
                    amounts_of.contains(&(chain.clone(), address.clone()))
                }
                _ => false,
            };
            if !covered && !index.contains_key(&chip) {
                index.insert(chip.clone(), chips.len());
                chips.push(chip);
            }
        }
        chips.sort_by_key(|chip| match chip {
            Chip::Amount { .. } => 0,
            Chip::Unbound { .. } => 1,
            Chip::Token { .. } => 2,
            Chip::Contract { .. } => 3,
            Chip::Wallet { .. } => 4,
        });
        chips
    }
}

/// `units` of a token with `decimals` as its whole part and fraction,
/// decimal digits. Exact for any number of decimals.
fn split_units(units: U256, decimals: u8) -> (String, String) {
    let digits = units.to_string();
    let decimals = usize::from(decimals);
    match digits.len().checked_sub(decimals) {
        Some(at) => (digits[..at].to_owned(), digits[at..].to_owned()),
        None => (String::new(), format!("{digits:0>decimals$}")),
    }
}

/// `units` of a token with `decimals`, as a person reads it: the whole part
/// grouped by thousands, at most six decimals (cut, not rounded), trailing
/// zeros dropped; `<0.000001` for a smaller amount but zero. Exact for any
/// number of decimals.
pub fn format_amount(units: U256, decimals: u8) -> String {
    let (int, frac) = split_units(units, decimals);
    format_digits(&int, &frac)
}

/// Whole part `int` and fraction `frac` exactly, without leading or
/// trailing zeros: `12.5`, `0`.
fn exact_digits(int: &str, frac: &str) -> String {
    let int = match int.trim_start_matches('0') {
        "" => "0",
        int => int,
    };
    match frac.trim_end_matches('0') {
        "" => int.to_owned(),
        frac => format!("{int}.{frac}"),
    }
}

/// Whole part `int` and fraction `frac`, decimal digits, as
/// [`format_amount`] shows them.
fn format_digits(int: &str, frac: &str) -> String {
    let int = match int.trim_start_matches('0') {
        "" => "0",
        int => int,
    };
    let cut = frac.get(..6).unwrap_or(frac).trim_end_matches('0');
    if int == "0" && cut.is_empty() && frac.bytes().any(|b| b != b'0') {
        return "<0.000001".into();
    }
    match cut.is_empty() {
        true => group(int),
        false => format!("{}.{cut}", group(int)),
    }
}

/// A plain decimal, `12.5`, as its whole part and fraction.
fn decimal(text: &str) -> Option<(&str, &str)> {
    let (int, frac) = text.split_once('.').unwrap_or((text, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    (!(int.is_empty() && frac.is_empty()) && digits(int) && digits(frac)).then_some((int, frac))
}

/// Whole tokens `int.frac` in base units of a token with `decimals`;
/// `None` when that is not a whole number of them.
fn base_units(int: &str, frac: &str, decimals: u8) -> Option<String> {
    let frac = frac.trim_end_matches('0');
    let pad = usize::from(decimals).checked_sub(frac.len())?;
    let units = format!("{int}{frac}{}", "0".repeat(pad));
    Some(match units.trim_start_matches('0') {
        "" => "0".to_owned(),
        units => units.to_owned(),
    })
}

/// `1234567` as `1,234,567`.
fn group(digits: &str) -> String {
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// An address as a title shows an unknown one: `0x8335…2913`, `EPjF…Dt1v`;
/// `None` for text that is not an EVM address or base58 of 32 bytes.
pub fn short_address(address: &str) -> Option<String> {
    let head = match address.starts_with("0x") {
        true => 6,
        false => 4,
    };
    let tail = address.len().checked_sub(4)?;
    looks_like_address(address).then(|| format!("{}…{}", &address[..head], &address[tail..]))
}

/// Whether `text` is an EVM address or base58 of 32 bytes.
fn looks_like_address(text: &str) -> bool {
    is_address(Family::Evm, text) || is_address(Family::Svm, text)
}

/// An address as chips compare and carry it: an EVM one in lower case, a
/// Solana key as written.
fn canonical(address: &str) -> String {
    match is_address(Family::Evm, address) {
        true => address.to_ascii_lowercase(),
        false => address.to_owned(),
    }
}

/// The same address: an EVM one in any case, a Solana key exactly.
fn same_address(a: &str, b: &str) -> bool {
    a == b || is_address(Family::Evm, a) && a.eq_ignore_ascii_case(b)
}

/// A symbol the host does not know, quoted: escaped to printable ASCII on
/// one line and cut to [`ECHO_MAX`] characters.
fn echo(text: &str) -> String {
    let escaped = text.escape_default().to_string();
    match escaped.char_indices().nth(ECHO_MAX) {
        Some((at, _)) => format!("\"{}…\"", &escaped[..at]),
        None => format!("\"{escaped}\""),
    }
}

/// Whether `text` shows as written, on one line: no control, line or
/// paragraph separator, direction or invisible formatting characters. Titles, names and symbols keep to it.
pub(crate) fn visible(text: &str) -> bool {
    !text.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '\u{00AD}'
                    | '\u{034F}'
                    | '\u{061C}'
                    | '\u{115F}'
                    | '\u{1160}'
                    | '\u{17B4}'
                    | '\u{17B5}'
                    | '\u{180B}'..='\u{180F}'
                    | '\u{200B}'..='\u{200F}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2060}'..='\u{206F}'
                    | '\u{3164}'
                    | '\u{FE00}'..='\u{FE0F}'
                    | '\u{FEFF}'
                    | '\u{FFA0}'
                    | '\u{FFF0}'..='\u{FFFB}'
                    | '\u{E0000}'..='\u{E0FFF}'
            )
    })
}

/// A name or label for a person: 1 to `max` characters that show as
/// written, without braces or surrounding spaces.
pub(crate) fn plain_name(text: &str, max: usize) -> bool {
    (1..=max).contains(&text.chars().count())
        && text.trim() == text
        && visible(text)
        && !text.contains(['{', '}'])
}

/// What a package says of its tool's display, from `[tools.<name>]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolDisplay {
    pub title: Option<String>,
    /// Path of a monochrome SVG in the bundle.
    pub icon: Option<String>,
    /// The field whose value is all that differs between rows the host may
    /// fold into one.
    pub group: Option<String>,
    /// `writes = true`: it stages or signs, so its titles name no
    /// `result.*`.
    pub writes: bool,
}

/// What a tool call returned, as far as its title may show it.
#[derive(Clone, Copy, Debug)]
pub enum ToolOutcome<'a> {
    /// Not returned yet, or failed.
    Pending,
    /// The `data` outcome's value: `result.*`.
    Data(&'a Value),
    /// A `prepared` or `sign` outcome: no `result.*`.
    Transaction,
}

/// A tool's display, checked and resolved once from its stored schema and
/// `[tools.<name>]`: what the release check runs on each tool
/// ([`ToolView::of`]), and what the host keeps to render each of its calls
/// ([`ToolView::display`]).
#[derive(Clone, Debug)]
pub struct ToolView {
    fields: Fields,
    title: Option<Template>,
}

impl ToolView {
    /// Checks the tool's `x-aomi` fields, and its `title` and `group`
    /// against them.
    pub fn of(schema: &Value, display: &ToolDisplay) -> Result<Self, String> {
        let fields = Fields::of_tool(schema, display.writes)?;
        let title = (display.title.as_ref())
            .map(|title| {
                Template::compile(title, &fields, Grammar::V1_1)
                    .map_err(|e| format!("title {title:?}: {e}"))
            })
            .transpose()?;
        if let Some(group) = &display.group
            && (group.starts_with("result.") || fields.slot(group).is_none())
        {
            return Err(format!("group {group} is not one of its fields"));
        }
        Ok(Self { fields, title })
    }

    /// A call's display: the title rendered with its arguments and, for a
    /// data outcome of a tool that does not write, its result, and the
    /// chips of its typed fields.
    pub fn display(
        &self,
        args: &Value,
        outcome: ToolOutcome,
        chain: &str,
        lookup: &dyn Lookup,
    ) -> Display {
        let outputs = match outcome {
            ToolOutcome::Data(data) if self.fields.outputs => Some(data),
            _ => None,
        };
        let call = Call::new(&self.fields, args, outputs, chain, &[], &[], lookup);
        call.display(self.title.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The fields a schema-less list of named values gives: for tests.
    fn slots(list: &[(&str, Kind, Option<Role>)]) -> Fields {
        Fields {
            slots: (list.iter())
                .map(|(path, kind, role)| Slot {
                    key: Key::parse(path).unwrap(),
                    declared: match kind {
                        Kind::Address => "address".into(),
                        kind => format!("{kind:?}"),
                    },
                    kind: kind.clone(),
                    role: role.clone(),
                    plain: *kind == Kind::Address,
                    len: None,
                })
                .collect(),
            outputs: list.iter().any(|(p, ..)| p.starts_with("result.")),
            ..Fields::default()
        }
    }

    const USDC: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
    const WALLET: &str = "0x1111111111111111111111111111111111111111";
    const ROUTER: &str = "0x2222222222222222222222222222222222222222";

    pub(crate) struct Host;

    fn usdc() -> Token {
        Token {
            symbol: "USDC".into(),
            name: "USD Coin".into(),
            decimals: 6,
            icon: Some("token:usdc".into()),
        }
    }

    impl Lookup for Host {
        fn chain_name(&self, chain: &str) -> Option<String> {
            match chain {
                "base" | "8453" => Some("Base".into()),
                "1" => Some("Ethereum".into()),
                "solana" => Some("Solana".into()),
                _ => None,
            }
        }
        fn wallet(&self, _: &str, address: &str) -> Option<String> {
            (address == WALLET).then(|| "Rabby".into())
        }
        fn token(&self, chain: &str, address: &str) -> Option<Token> {
            (address.eq_ignore_ascii_case(USDC) && chain != "1").then(usdc)
        }
        fn token_by_symbol(&self, _: &str, symbol: &str) -> Option<(String, Token)> {
            (symbol == "USDC").then(|| (USDC.to_owned(), usdc()))
        }
        fn native(&self, chain: &str) -> Option<Token> {
            let (symbol, decimals) = match chain {
                "solana" => ("SOL", 9),
                _ => ("ETH", 18),
            };
            Some(Token {
                symbol: symbol.into(),
                name: symbol.into(),
                decimals,
                icon: None,
            })
        }
        fn contract(&self, _: &str, address: &str) -> Option<String> {
            (address == ROUTER).then(|| "Uniswap router".into())
        }
        fn decimals(&self, chain: &str, address: &str) -> Option<u8> {
            (chain == "1" && address.eq_ignore_ascii_case(USDC)).then_some(18)
        }
    }

    fn uint() -> Kind {
        Kind::Uint {
            max: U256::from(u128::MAX),
        }
    }

    fn approve() -> Fields {
        let mut fields = slots(&[
            ("token", Kind::Address, Some(Role::Address)),
            ("spender", Kind::Address, Some(Role::Address)),
            ("amount", uint(), None),
            ("flag", Kind::Other, None),
        ]);
        assert!(fields.bind("amount", "token"));
        fields
    }

    fn compile(title: &str, fields: &Fields) -> Result<Template, String> {
        Template::compile(title, fields, Grammar::V1_1)
    }

    fn render(fields: &Fields, title: &str, inputs: Value) -> Display {
        let template = compile(title, fields).unwrap();
        let call = Call::new(fields, &inputs, None, "base", &[USDC], &[], &Host);
        call.display(Some(&template))
    }

    #[test]
    fn addresses_resolve_wallet_token_contract_then_short() {
        let fields = approve();
        let shown = render(
            &fields,
            "Approve {amount} {token} for {spender}",
            json!({ "token": USDC, "spender": ROUTER, "amount": "1500000" }),
        );
        assert_eq!(
            shown.title.as_deref(),
            Some("Approve 1.5 USDC for Uniswap router")
        );
        // The token is the called contract: only its amount is a chip.
        assert_eq!(
            shown.chips,
            vec![
                Chip::Amount {
                    chain: "base".into(),
                    address: Some(USDC.into()),
                    amount: "1.5".into(),
                    units: Some("1500000".into()),
                    whole: Some("1.5".into()),
                    decimals: Some(6),
                    token: Some(usdc()),
                    count: 1,
                },
                Chip::Contract {
                    chain: "base".into(),
                    address: ROUTER.into(),
                    name: "Uniswap router".into(),
                },
            ]
        );
        let unknown = "0x9999999999999999999999999999999999999999";
        let shown = render(
            &fields,
            "Approve {token.name} for {spender}",
            json!({ "token": USDC, "spender": unknown, "amount": "1" }),
        );
        assert_eq!(
            shown.title.as_deref(),
            Some("Approve USD Coin for 0x9999…9999")
        );
        let shown = render(
            &fields,
            "Pay {spender} on {chain}",
            json!({ "token": USDC, "spender": WALLET, "amount": u128::MAX.to_string() }),
        );
        assert_eq!(shown.title.as_deref(), Some("Pay Rabby on Base"));
        assert!(
            shown
                .chips
                .iter()
                .any(|c| matches!(c, Chip::Amount { amount, units: None, .. } if amount == "all"))
        );
        assert!(
            shown
                .chips
                .iter()
                .any(|c| matches!(c, Chip::Wallet { name, .. } if name == "Rabby"))
        );
    }

    #[test]
    fn a_name_is_only_a_vouched_tokens() {
        let fields = approve();
        // A wallet or contract is never a token's full name.
        let shown = render(
            &fields,
            "Approve {token.name} for {spender.name}",
            json!({ "token": WALLET, "spender": ROUTER }),
        );
        assert_eq!(
            shown.title.as_deref(),
            Some("Approve 0x1111…1111 for 0x2222…2222")
        );
        // Text that is not an address shows nothing.
        let shown = render(&fields, "Approve {token}", json!({ "token": "USDC" }));
        assert_eq!(shown.title, None);
        assert!(shown.chips.is_empty());
    }

    #[test]
    fn a_missing_value_renders_no_title() {
        let shown = render(&approve(), "Approve {token}", json!({ "spender": ROUTER }));
        assert_eq!(shown.title, None);
        assert_eq!(shown.chips.len(), 1);
    }

    #[test]
    fn templates_name_only_values_a_title_can_show() {
        let fields = approve();
        let error = |title: &str| compile(title, &fields).unwrap_err();
        assert!(error("{token} approval").contains("start with a word"));
        assert!(error("… approve {token}").contains("start with a word"));
        assert!(error("Approve {token} ").contains("start with a word"));
        assert!(error("Approve\u{202e} {token}").contains("invisible"));
        assert!(error("Approve\u{2028}{token}").contains("invisible"));
        assert!(error("Approve {token}\u{2029}x").contains("invisible"));
        assert!(error(&format!("Approve {}", "x".repeat(48))).contains("at most 48"));
        assert!(error("Approve\n{token}").contains("one line"));
        assert!(error("Approve {token").contains("not closed"));
        assert!(error("Approve token}").contains("has no {"));
        assert!(error("Approve {}").contains("names nothing"));
        assert!(error("Approve {owner}").contains("is not one of its values"));
        assert!(error("Approve {flag}").contains("a title shows addresses"));
        assert!(error("Approve {amount.name}").contains("is not a token"));
        assert!(error("Check {result.balance}").contains("only reads have outputs"));
        let unbound = slots(&[("amount", uint(), None)]);
        let message = compile("Send {amount}", &unbound).unwrap_err();
        assert!(message.contains("bound to no token"), "{message}");
        assert!(compile("Approve {token.name} on {chain}", &fields).is_ok());
    }

    #[test]
    fn width_counts_each_placeholder_as_six() {
        let fields = approve();
        // 42 characters and one placeholder: 48.
        let fits = format!("{} {{token}}", "x".repeat(41));
        assert!(compile(&fits, &fields).is_ok());
        assert!(
            compile(&format!("x{fits}"), &fields)
                .unwrap_err()
                .contains("49 wide")
        );
        // Short placeholders count as six, long ones too.
        let short = slots(&[("a", Kind::Address, Some(Role::Address))]);
        let eight = format!("{} {}", "x".repeat(6), ["{a}"; 7].join(" "));
        assert_eq!(eight.chars().count(), 34);
        assert!(compile(&eight, &short).unwrap_err().contains("55 wide"));
        let long = slots(&[("averyveryverylongname", Kind::Address, Some(Role::Address))]);
        let one = format!("{} {{averyveryverylongname}}", "x".repeat(41));
        assert!(one.chars().count() > TITLE_MAX && compile(&one, &long).is_ok());
    }

    #[test]
    fn grammar_1_0_keeps_what_1_0_accepted() {
        let fields = approve();
        let old = |title: &str| Template::compile(title, &fields, Grammar::V1_0);
        // 1.0 took trailing spaces and counted characters as written.
        assert!(old("Approve {token} ").is_ok());
        assert!(compile("Approve {token} ", &fields).is_err());
        let short = slots(&[("a", Kind::Address, Some(Role::Address))]);
        let wide = format!("{} {}", "x".repeat(30), ["{a}"; 3].join(" "));
        assert!(Template::compile(&wide, &short, Grammar::V1_0).is_ok());
        assert!(compile(&wide, &short).unwrap_err().contains("51 wide"));
        // Only address arguments, never 1.1 placeholders.
        assert!(old("Approve {amount}").unwrap_err().contains("^1.1"));
        assert!(old("Approve {token.name}").is_err());
        assert!(old("Approve on {chain}").is_err());
        // A stored title renders under either.
        assert!(Template::stored("Approve {token} ", &fields).is_some());
        // 1.0's `{chain}` was an argument named chain.
        let chain = slots(&[("chain", Kind::Address, Some(Role::Address))]);
        assert!(
            compile("Pay {chain}", &chain)
                .unwrap_err()
                .contains("call's chain")
        );
        let template = Template::stored("Pay {chain}", &chain).unwrap();
        assert_eq!(
            template.parts[1],
            Part::Value {
                key: Key::input("chain"),
                name: false
            }
        );
    }

    #[test]
    fn amounts_bind_only_to_an_address_or_native() {
        let mut fields = approve();
        assert!(!fields.bind("amount", "flag"));
        assert!(!fields.bind("flag", "token"));
        assert!(!fields.bind("amount", "result.asset"));
        assert!(fields.bind("amount", NATIVE));
        let shown = render(
            &fields,
            "Stake {amount}",
            json!({ "amount": "2500000000000000000" }),
        );
        assert_eq!(shown.title.as_deref(), Some("Stake 2.5"));
        assert!(
            matches!(&shown.chips[0], Chip::Amount { address: None, token: Some(t), .. } if t.symbol == "ETH")
        );
    }

    #[test]
    fn amounts_are_exact_at_any_decimals() {
        let f = |units: U256, d| format_amount(units, d);
        let n = |units: u128| U256::from(units);
        let ten = |p: u8| U256::from(10u8).pow(U256::from(p));
        assert_eq!(f(n(1_500_000), 6), "1.5");
        assert_eq!(f(n(1_234_567_890_000), 6), "1,234,567.89");
        assert_eq!(f(n(1), 6), "0.000001");
        assert_eq!(f(n(1), 7), "<0.000001");
        assert_eq!(f(n(1), 18), "<0.000001");
        assert_eq!(f(n(1), 2), "0.01");
        assert_eq!(f(n(0), 6), "0");
        assert_eq!(f(n(0), 255), "0");
        assert_eq!(f(n(42), 0), "42");
        assert_eq!(f(n(1_999_999), 6), "1.999999");
        assert_eq!(f(n(19_999_999), 7), "1.999999");
        assert_eq!(f(ten(77), 77), "1");
        assert_eq!(f(ten(77), 78), "0.1");
        assert_eq!(f(U256::MAX, 77), "1.15792");
        assert_eq!(f(U256::MAX, 78), "0.115792");
        assert_eq!(f(U256::MAX, 255), "<0.000001");
        // Whole tokens use the same rule.
        let whole = |t: &str| decimal(t).map(|(i, f)| format_digits(i, f));
        assert_eq!(whole("0012.5000").as_deref(), Some("12.5"));
        assert_eq!(whole("0.0000001").as_deref(), Some("<0.000001"));
        assert_eq!(whole("0.000001").as_deref(), Some("0.000001"));
        assert_eq!(
            whole("0.1000000000000000055511151231257827").as_deref(),
            Some("0.1")
        );
        assert_eq!(
            whole("9007199254740993").as_deref(),
            Some("9,007,199,254,740,993")
        );
        assert_eq!(whole("1e5"), None);
        assert_eq!(whole(" 1"), None);
        assert_eq!(whole("."), None);
        assert_eq!(base_units("1", "5", 6).as_deref(), Some("1500000"));
        assert_eq!(base_units("0", "0000001", 6), None);
        assert_eq!(base_units("0", "", 6).as_deref(), Some("0"));
    }

    #[test]
    fn addresses_shorten_only_when_valid() {
        assert_eq!(short_address(USDC).as_deref(), Some("0x8335…2913"));
        assert_eq!(
            short_address("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v").as_deref(),
            Some("EPjF…Dt1v")
        );
        for text in ["USDC", "aéééééééééé", "", "0x12"] {
            assert_eq!(short_address(text), None, "{text}");
        }
        assert_eq!(echo("A\"B\u{202e}C"), "\"A\\\"B\\u{202e}C\"");
        assert_eq!(echo(&"x".repeat(20)), format!("\"{}…\"", "x".repeat(16)));
        // Base58 keys differ by case; EVM addresses do not.
        assert!(same_address(USDC, &USDC.to_uppercase().replace("0X", "0x")));
        assert!(!same_address(
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
            "ePjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
        ));
    }

    fn swap_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "chain_id": { "type": "integer", X_AOMI: "chain" },
                "token_in": { "type": "string", X_AOMI: { "token": "chain_id" } },
                "token_out": { "type": "string", X_AOMI: { "token": "chain_id" } },
                "amount_in": { "type": "string", X_AOMI: { "amount": "token_in" } },
                "raw_in": { "type": "string", X_AOMI: { "amount_raw": "token_in" } },
                "wallet": { "type": ["string", "null"], X_AOMI: "wallet" },
                "slippage_bps": { "type": "integer" }
            },
            X_AOMI: { "result": {
                "type": "object",
                "properties": {
                    "amount_out": { "type": "string", X_AOMI: { "amount_raw": "token_out" } }
                }
            } }
        })
    }

    fn titled(title: &str) -> ToolDisplay {
        ToolDisplay {
            title: Some(title.into()),
            ..ToolDisplay::default()
        }
    }

    fn tool(title: &str, args: Value) -> Display {
        ToolView::of(&swap_schema(), &titled(title))
            .unwrap()
            .display(&args, ToolOutcome::Pending, "8453", &Host)
    }

    #[test]
    fn tool_titles_use_their_annotated_fields() {
        let schema = swap_schema();
        let title = "Swap {amount_in} {token_in} for {token_out}";
        ToolView::of(
            &schema,
            &ToolDisplay {
                group: Some("wallet".into()),
                ..titled(title)
            },
        )
        .unwrap();
        let args = json!({ "chain_id": 8453, "token_in": "USDC", "token_out": "PEPE", "amount_in": "0.4600", "wallet": WALLET });
        let shown = tool(title, args);
        assert_eq!(shown.title.as_deref(), Some("Swap 0.46 USDC for \"PEPE\""));
        assert!(
            matches!(&shown.chips[0], Chip::Amount { amount, units: Some(u), address: Some(a), .. } if amount == "0.46" && u == "460000" && a == USDC)
        );
        assert!(matches!(shown.chips.last(), Some(Chip::Wallet { name, .. }) if name == "Rabby"));
        let result = json!({ "amount_out": "2000000" });
        let args =
            json!({ "chain_id": 8453, "token_in": "PEPE", "token_out": USDC, "amount_in": "5" });
        let got = titled("Get {result.amount_out} {token_out} on {chain}");
        let shown = ToolView::of(&schema, &got).unwrap().display(
            &args,
            ToolOutcome::Data(&result),
            "1",
            &Host,
        );
        assert_eq!(shown.title.as_deref(), Some("Get 2 USDC on Base"));
        // The PEPE amount is of no token the host knows; USDC's token chip
        // is its amount's.
        assert!(
            matches!(&shown.chips[..], [Chip::Amount { amount, .. }, Chip::Unbound { amount: pepe, units: None, .. }] if amount == "2" && pepe == "5"),
            "{:?}",
            shown.chips
        );
        // A transaction outcome has no result.
        let shown = ToolView::of(&schema, &got).unwrap().display(
            &args,
            ToolOutcome::Transaction,
            "1",
            &Host,
        );
        assert_eq!(shown.title, None);
    }

    #[test]
    fn tool_values_resolve_or_the_title_does_not_render() {
        // A wallet field that is no address, an unknown chain.
        assert_eq!(
            tool(
                "Pay {wallet}",
                json!({ "chain_id": 8453, "wallet": "USDC" })
            )
            .title,
            None
        );
        let pay = tool(
            "Pay {wallet}",
            json!({ "chain_id": 8453, "wallet": ROUTER }),
        );
        assert_eq!(pay.title.as_deref(), Some("Pay 0x2222…2222"));
        assert!(pay.chips.is_empty());
        assert_eq!(
            tool("Swap on {chain}", json!({ "chain_id": 999 })).title,
            None
        );
        // An unknown symbol is escaped and cut.
        let odd = tool(
            "Swap {token_in}",
            json!({ "chain_id": 8453, "token_in": "A\"B\u{202e}C" }),
        );
        assert_eq!(odd.title.as_deref(), Some("Swap \"A\\\"B\\u{202e}C\""));
        // A token field holding a wallet or a contract shows it as such.
        let routed = tool(
            "Swap {token_in}",
            json!({ "chain_id": 8453, "token_in": ROUTER }),
        );
        assert_eq!(routed.title.as_deref(), Some("Swap Uniswap router"));
        // Base units of unknown decimals are no title, but an exact chip.
        let unknown = "0x9999999999999999999999999999999999999999";
        let raw = tool(
            "Swap {raw_in}",
            json!({ "chain_id": 8453, "token_in": unknown, "raw_in": "1500000" }),
        );
        assert_eq!(raw.title, None);
        assert!(
            matches!(&raw.chips[0], Chip::Amount { amount, decimals: None, units: Some(u), .. } if amount == "1500000" && u == "1500000")
        );
        let dust = tool(
            "Swap {amount_in}",
            json!({ "chain_id": 8453, "token_in": USDC, "amount_in": "0.0000001" }),
        );
        assert_eq!(dust.title.as_deref(), Some("Swap <0.000001"));
        assert!(matches!(&dust.chips[0], Chip::Amount { units: None, .. }));
        // A JSON number amount that lost digits is not shown.
        let float = tool(
            "Swap {amount_in}",
            json!({ "chain_id": 8453, "token_in": USDC, "amount_in": 0.1 }),
        );
        assert_eq!(float.title, None);
    }

    #[test]
    fn a_tool_chain_never_falls_back() {
        // The bound chain field is missing: no title; the amount is of no
        // token, on no chain.
        let shown = tool(
            "Swap {amount_in}",
            json!({ "token_in": USDC, "amount_in": "1" }),
        );
        assert_eq!(shown.title, None);
        assert!(
            matches!(&shown.chips[..], [Chip::Unbound { chain: None, .. }]),
            "{:?}",
            shown.chips
        );
        // Different decimals on two chains: each amount uses its own.
        let base = tool(
            "Swap {raw_in}",
            json!({ "chain_id": 8453, "token_in": USDC, "raw_in": "1000000" }),
        );
        let main = tool(
            "Swap {raw_in}",
            json!({ "chain_id": 1, "token_in": USDC, "raw_in": "1000000" }),
        );
        assert_eq!(base.title.as_deref(), Some("Swap 1"));
        assert_eq!(main.title.as_deref(), Some("Swap <0.000001"));
        // Two chain fields: what names no chain is refused.
        let mut bridge = swap_schema();
        bridge["properties"]["to_chain"] = json!({ "type": "integer", X_AOMI: "chain" });
        assert!(
            ToolView::of(&bridge, &titled("Bridge on {chain}"))
                .unwrap_err()
                .contains("two chain fields")
        );
        bridge["properties"]["coin"] = json!({ "type": "string", X_AOMI: "token" });
        assert!(
            ToolView::of(&bridge, &ToolDisplay::default())
                .unwrap_err()
                .contains("two chain fields")
        );
    }

    #[test]
    fn tool_annotations_are_checked() {
        let refuse = |patch: Value, message: &str| {
            let mut schema = swap_schema();
            for (field, meta) in patch.as_object().unwrap() {
                schema["properties"][field][X_AOMI] = meta.clone();
            }
            let error = ToolView::of(&schema, &ToolDisplay::default()).unwrap_err();
            assert!(error.contains(message), "{error}");
        };
        refuse(json!({ "token_in": "coin" }), "is \"chain\"");
        refuse(
            json!({ "token_in": { "token": "slippage_bps" } }),
            "is not a chain field",
        );
        refuse(
            json!({ "token_in": { "token": "nowhere" } }),
            "is not a field it can name",
        );
        refuse(
            json!({ "amount_in": { "amount": "chain_id" } }),
            "is not a token field",
        );
        refuse(
            json!({ "amount_in": { "amount": "result.amount_out" } }),
            "is not a field it can name",
        );
        refuse(
            json!({ "slippage_bps": "wallet" }),
            "a token or wallet is a string",
        );
        refuse(
            json!({ "wallet": { "token": "chain_id", "x": 1 } }),
            "is \"chain\"",
        );
        let mut number = swap_schema();
        number["properties"]["amount_in"]["type"] = json!("number");
        assert!(
            ToolView::of(&number, &ToolDisplay::default())
                .unwrap_err()
                .contains("loses digits")
        );
        let mut nested = swap_schema();
        nested["properties"]["route"] = json!({ "type": "object", "properties": { "via": { "type": "string", X_AOMI: "token" } } });
        assert!(
            ToolView::of(&nested, &ToolDisplay::default())
                .unwrap_err()
                .contains("properties.route.properties.via")
        );
        let mut dotted = swap_schema();
        dotted["properties"]["a.b"] = json!({ "type": "string", X_AOMI: "wallet" });
        assert!(
            ToolView::of(&dotted, &ToolDisplay::default())
                .unwrap_err()
                .contains("dot")
        );
        dotted["properties"]["a.b"] = json!({ "type": "string" });
        assert!(
            ToolView::of(&dotted, &titled("Pay {a.b}"))
                .unwrap_err()
                .contains("not one of its values")
        );
        for root in [
            json!({ "result": 1 }),
            json!({ "result": { "type": "object" } }),
            json!({ "result": { "properties": {} }, "extra": 1 }),
            json!({ "result": { "type": "string", "properties": {} } }),
            json!({ "result": { "type": ["object", "string"], "properties": {} } }),
        ] {
            let mut schema = swap_schema();
            schema[X_AOMI] = root;
            assert!(
                ToolView::of(&schema, &ToolDisplay::default())
                    .unwrap_err()
                    .contains("only the result schema")
            );
        }
        let schema = swap_schema();
        let title = |t: &str| ToolView::of(&schema, &titled(t));
        assert!(
            title("Swap {slippage_bps}")
                .unwrap_err()
                .contains("bound to no token")
        );
        assert!(title("Swap on {chain}").is_ok());
        let group = ToolView::of(
            &schema,
            &ToolDisplay {
                group: Some("result.amount_out".into()),
                ..ToolDisplay::default()
            },
        );
        assert!(group.unwrap_err().contains("group"));
        let plain = json!({ "type": "object", "properties": { "q": { "type": "string" } } });
        assert!(
            ToolView::of(&plain, &titled("Search on {chain}"))
                .unwrap_err()
                .contains("#[aomi(chain)]")
        );
    }

    #[test]
    fn unequal_amounts_stay_two_chips() {
        let mut schema = swap_schema();
        schema["properties"]["amount_min"] =
            json!({ "type": "string", X_AOMI: { "amount": "token_in" } });
        // Below a base unit of USDC, and of a token of unknown decimals:
        // both show as 1, and are two quantities.
        let unknown = "0x9999999999999999999999999999999999999999";
        for token in [USDC, unknown] {
            let args = json!({ "chain_id": 8453, "token_in": token, "amount_in": "1.00000001", "amount_min": "1.00000002" });
            let shown = ToolView::of(&schema, &ToolDisplay::default())
                .unwrap()
                .display(&args, ToolOutcome::Pending, "8453", &Host);
            let wholes: Vec<_> = (shown.chips.iter())
                .filter_map(|c| match c {
                    Chip::Amount { amount, whole, .. } => Some((amount.as_str(), whole.as_deref())),
                    _ => None,
                })
                .collect();
            assert_eq!(
                wholes,
                [("1", Some("1.00000001")), ("1", Some("1.00000002"))],
                "{token}"
            );
        }
        // The same quantity twice is one chip.
        let args =
            json!({ "chain_id": 8453, "token_in": USDC, "amount_in": "1.50", "amount_min": "1.5" });
        let shown = ToolView::of(&schema, &ToolDisplay::default())
            .unwrap()
            .display(&args, ToolOutcome::Pending, "8453", &Host);
        assert_eq!(shown.chips.len(), 1);
    }

    #[test]
    fn an_unknown_chain_resolves_nothing() {
        // The host vouches for USDC on any chain but 1; chain 999 it does
        // not know.
        let shown = tool(
            "Swap {amount_in} {token_in}",
            json!({ "chain_id": 999, "token_in": USDC, "amount_in": "5", "wallet": WALLET }),
        );
        assert_eq!(shown.title, None);
        assert!(
            matches!(&shown.chips[..], [Chip::Unbound { chain: None, .. }]),
            "{:?}",
            shown.chips
        );
    }

    #[test]
    fn one_address_in_two_spellings_is_one_chip() {
        let checksummed = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
        let args = json!({ "chain_id": 8453, "token_in": USDC, "token_out": checksummed, "amount_in": "2" });
        let display = titled("Swap {amount_in} {token_in} for {token_out}");
        let shown = ToolView::of(&swap_schema(), &display).unwrap().display(
            &args,
            ToolOutcome::Pending,
            "8453",
            &Host,
        );
        assert_eq!(shown.chips.len(), 1, "{:?}", shown.chips);
        let args = json!({ "chain_id": 8453, "token_in": checksummed, "token_out": USDC, "wallet": WALLET.to_uppercase().replace("0X", "0x") });
        let shown = ToolView::of(&swap_schema(), &display).unwrap().display(
            &args,
            ToolOutcome::Pending,
            "8453",
            &Host,
        );
        let tokens = (shown.chips.iter())
            .filter(|c| matches!(c, Chip::Token { .. }))
            .count();
        assert_eq!(tokens, 1, "{:?}", shown.chips);
        // Amounts too: 2 USDC in, 2 USDC out, spelled two ways.
        let args = json!({ "chain_id": 8453, "token_in": USDC, "token_out": checksummed, "amount_in": "2" });
        let out = json!({ "amount_out": "2000000" });
        let shown = ToolView::of(&swap_schema(), &display).unwrap().display(
            &args,
            ToolOutcome::Data(&out),
            "8453",
            &Host,
        );
        let amounts = (shown.chips.iter())
            .filter(|c| matches!(c, Chip::Amount { .. }))
            .count();
        assert_eq!(amounts, 1, "{:?}", shown.chips);
    }

    #[test]
    fn a_tool_that_writes_has_no_outputs() {
        let schema = swap_schema();
        let got = "Got {result.amount_out} {token_out}";
        assert!(ToolView::of(&schema, &titled(got)).is_ok());
        let writes = ToolDisplay {
            writes: true,
            ..titled(got)
        };
        assert!(
            ToolView::of(&schema, &writes)
                .unwrap_err()
                .contains("only reads have outputs")
        );
        // Its data outcome fills no result: no amount out.
        let args = json!({ "chain_id": 8453, "token_out": USDC });
        let result = json!({ "amount_out": "2000000" });
        let view = ToolView::of(
            &schema,
            &ToolDisplay {
                writes: true,
                ..ToolDisplay::default()
            },
        );
        let shown = view
            .unwrap()
            .display(&args, ToolOutcome::Data(&result), "8453", &Host);
        assert!(
            !shown.chips.iter().any(|c| matches!(c, Chip::Amount { .. })),
            "{:?}",
            shown.chips
        );
    }
}
