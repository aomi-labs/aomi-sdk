//! Titles and chips (sdk/wit/CONTRACT.md §17): the template language of
//! `[onchain.<label>.title]` and `[tools.<name>] title`, what each
//! placeholder may name, and the one rendering the host uses.
//!
//! A call's values are named the same way in both places: its inputs by
//! name (an unnamed one by position, a tuple or struct member as
//! `<arg>.<member>`), a read's or tool's outputs as `result.<name>`
//! (`result.0` for an unnamed one). A title shows a value only when its type
//! says how:
//!
//! - an address or public key resolves, in order, to the person's wallet,
//!   a token the host vouches for, a contract some package's `[onchain]`
//!   names, or a short address; `{x.name}` is a token's full name;
//! - an integer only when bound to a token (`[onchain.<label>.amounts]`,
//!   `#[aomi(amount = "..")]`), formatted with that token's decimals;
//! - a tool's chain and wallet fields (`#[aomi(chain)]`, `#[aomi(wallet)]`),
//!   and `{chain}`, the call's chain.
//!
//! Nothing is read from a chain to render: every value comes from the call.

use alloy_primitives::U256;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The longest title template, in characters.
pub const TITLE_MAX: usize = 48;

/// The amount target that means the chain's native coin.
pub const NATIVE: &str = "native";

/// The `x-aomi` schema keyword a tool's fields carry (CONTRACT.md §17).
pub const X_AOMI: &str = "x-aomi";

/// What the host knows about the addresses, tokens and chains of a call.
/// `chain` is the chain as the call names it: the `[onchain]` chain name
/// (`base`, `solana`) for a contract call, the chain field's value as text
/// for a tool (`8453`, `base`), or the host's own chain of the call when a
/// tool has no chain field.
pub trait Lookup {
    /// The chain's display name (`Base`).
    fn chain_name(&self, chain: &str) -> Option<String>;
    /// The person's wallet at `address`, by the name it shows (`Rabby`).
    fn wallet(&self, chain: &str, address: &str) -> Option<String>;
    /// The token the host vouches for at `address`.
    fn token(&self, chain: &str, address: &str) -> Option<Token>;
    /// The vouched token a tool names by `symbol`, with its address.
    fn token_by_symbol(&self, chain: &str, symbol: &str) -> Option<(String, Token)>;
    /// The chain's native coin.
    fn native(&self, chain: &str) -> Option<Token>;
    /// The name some package's `[onchain]` gives the contract at `address`
    /// (`Aave pool`).
    fn contract(&self, chain: &str, address: &str) -> Option<String>;
    /// The decimals of any token at `address`, vouched or not.
    fn decimals(&self, chain: &str, address: &str) -> Option<u8>;
}

/// A token's facts as the host vouches for them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

/// One chip, from the call's typed values: amounts first, then tokens,
/// contracts and wallets, each once. The called contract is never one; the
/// host adds the chain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Chip {
    /// An amount of a token; `token` is `None` when the host does not vouch
    /// for it, `address` is `None` for the native coin, and `amount` is in
    /// base units when the decimals are unknown (`decimals` then `None`).
    Amount {
        chain: String,
        address: Option<String>,
        amount: String,
        decimals: Option<u8>,
        token: Option<Token>,
    },
    Token {
        chain: String,
        address: String,
        token: Option<Token>,
    },
    /// A contract some package names, other than the one called.
    Contract {
        chain: String,
        address: String,
        name: String,
    },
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
    /// A JSON number of a tool.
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
        chain: Option<String>,
    },
    /// An amount of the token at value `token` (a path, or [`NATIVE`]), in
    /// base units when `raw`, else in whole tokens.
    Amount {
        token: String,
        raw: bool,
    },
    Chain,
    Wallet,
}

/// One value a template may name.
#[derive(Clone, Debug)]
pub(crate) struct Slot {
    pub path: String,
    /// The type as declared, for messages.
    pub declared: String,
    pub kind: Kind,
    pub role: Option<Role>,
}

/// The values of one function, instruction, account or tool.
#[derive(Clone, Debug, Default)]
pub(crate) struct Fields {
    pub slots: Vec<Slot>,
    /// `result.*` exists: a read, an account or a tool.
    pub outputs: bool,
    /// Names both an argument and an account (Solana): never a placeholder.
    pub ambiguous: Vec<String>,
    /// A tool: `{chain}` is its chain field.
    pub tool: bool,
}

impl Fields {
    pub(crate) fn slot(&self, path: &str) -> Option<&Slot> {
        self.slots.iter().find(|s| s.path == path)
    }

    /// The tool's chain field, the one `#[aomi(chain)]` marks.
    fn chain_slot(&self) -> Option<&Slot> {
        (self.slots.iter()).find(|s| s.role == Some(Role::Chain) && !s.path.contains('.'))
    }

    /// Binds integer `key` to the token at `target` ([`NATIVE`] or an address
    /// value): `[onchain.<label>.amounts]`. Returns whether it applies here:
    /// both exist with those types.
    pub(crate) fn bind(&mut self, key: &str, target: &str) -> bool {
        let token = target == NATIVE
            || self.slot(target).is_some_and(|s| s.kind == Kind::Address)
                && (self.outputs || !target.starts_with("result."));
        match self.slots.iter_mut().find(|s| s.path == key) {
            Some(slot) if token && matches!(slot.kind, Kind::Uint { .. }) => {
                slot.role = Some(Role::Amount {
                    token: target.to_owned(),
                    raw: true,
                });
                true
            }
            _ => false,
        }
    }

    /// The slots of a tool's JSON Schema: its top-level properties as
    /// inputs, typed by their `x-aomi`, and the properties of the schema
    /// under the root's `x-aomi.result` as `result.*`. Every `x-aomi` is
    /// checked: its form, the field it names and the type it goes on.
    pub(crate) fn of_tool(schema: &Value) -> Result<Self, String> {
        let mut fields = Fields {
            tool: true,
            ..Fields::default()
        };
        let root = schema.get(X_AOMI);
        let result = match root {
            None => None,
            Some(Value::Object(meta)) if meta.keys().all(|k| k == "result") => meta.get("result"),
            Some(_) => {
                return Err(format!(
                    "the root {X_AOMI} holds only the result schema: {{\"result\": {{..}}}}"
                ));
            }
        };
        for (path, at) in [("", Some(schema)), ("result.", result)] {
            let Some(at) = at else { continue };
            fields.outputs |= !path.is_empty();
            for (name, property) in at["properties"].as_object().into_iter().flatten() {
                let (declared, kind) = json_kind(property);
                let role = match property.get(X_AOMI) {
                    None => None,
                    Some(meta) => {
                        Some(tool_role(meta).map_err(|e| format!("field {name}: {X_AOMI} {e}"))?)
                    }
                };
                fields.slots.push(Slot {
                    path: format!("{path}{name}"),
                    declared,
                    kind,
                    role,
                });
            }
            if let Some(nested) = nested_meta(at) {
                return Err(format!(
                    "{X_AOMI} at {nested}: only the tool's top-level fields and result fields carry it"
                ));
            }
        }
        for slot in &fields.slots {
            fields
                .check_role(slot)
                .map_err(|e| format!("field {}: {e}", slot.path))?;
        }
        Ok(fields)
    }

    /// A tool field's `x-aomi` against its type and the field it names.
    fn check_role(&self, slot: &Slot) -> Result<(), String> {
        let output = slot.path.starts_with("result.");
        // A result field may name an input or another result field; an input
        // only an input.
        let named = |target: &str| {
            let found = self
                .slot(target)
                .filter(|_| output || !target.starts_with("result."));
            found.ok_or_else(|| format!("{target} is not a field it can name"))
        };
        let text = slot.kind == Kind::Text;
        match &slot.role {
            None | Some(Role::Address) => Ok(()),
            Some(Role::Chain) if text || matches!(slot.kind, Kind::Uint { .. }) => Ok(()),
            Some(Role::Wallet) | Some(Role::Token { .. }) if !text => Err(format!(
                "a token or wallet is a string, not {}",
                slot.declared
            )),
            Some(Role::Wallet) => Ok(()),
            Some(Role::Token { chain }) => match chain {
                None => Ok(()),
                Some(chain) if named(chain)?.role == Some(Role::Chain) => Ok(()),
                Some(chain) => Err(format!("its chain {chain} is not a chain field")),
            },
            Some(Role::Amount { token, raw }) => {
                let number = match raw {
                    true => matches!(slot.kind, Kind::Uint { .. } | Kind::Text),
                    false => matches!(slot.kind, Kind::Uint { .. } | Kind::Number | Kind::Text),
                };
                if !number {
                    return Err(format!(
                        "an amount is a number or a string, not {}",
                        slot.declared
                    ));
                }
                match token.as_str() {
                    NATIVE => Ok(()),
                    token if matches!(named(token)?.role, Some(Role::Token { .. })) => Ok(()),
                    token => Err(format!("its token {token} is not a token field")),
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
                    chain: Some(value.to_owned()),
                }),
                "amount" | "amount_raw" => Ok(Role::Amount {
                    token: value.to_owned(),
                    raw: key == "amount_raw",
                }),
                _ => Err(form.into()),
            }
        }
        _ => Err(form.into()),
    }
}

/// The first place in `schema` that carries `x-aomi` other than its own
/// (the result schema at the root) and its top-level fields' own.
fn nested_meta(schema: &Value) -> Option<String> {
    let object = schema.as_object()?;
    for (key, value) in object {
        let found = match key.as_str() {
            X_AOMI => None,
            "properties" => (value.as_object().into_iter().flatten()).find_map(|(name, field)| {
                let inner = field.as_object().into_iter().flatten();
                inner
                    .filter(|(k, _)| *k != X_AOMI)
                    .find_map(|(k, v)| carried(v).map(|at| format!("{name}.{k}{at}")))
            }),
            _ => carried(value).map(|at| format!("{key}{at}")),
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Where in `value`, itself included, `x-aomi` is.
fn carried(value: &Value) -> Option<String> {
    match value {
        Value::Object(object) if object.contains_key(X_AOMI) => Some(String::new()),
        Value::Object(object) => {
            (object.iter()).find_map(|(k, v)| carried(v).map(|at| format!(".{k}{at}")))
        }
        Value::Array(items) => items.iter().find_map(carried),
        _ => None,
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

/// One part of a compiled title.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    /// A value; `name` for `{x.name}`, a token's full name.
    Value {
        path: String,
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
    /// Checks `text`: a few words on one line, at most [`TITLE_MAX`]
    /// characters, starting with a word, each placeholder naming a value of
    /// `fields` a title can show.
    pub(crate) fn compile(text: &str, fields: &Fields) -> Result<Self, String> {
        if text.chars().count() > TITLE_MAX
            || text.chars().any(char::is_control)
            || text.trim() != text
            || text.starts_with('{')
            || text.is_empty()
        {
            return Err(format!(
                "a few words on one line, at most {TITLE_MAX} characters, that start with a word"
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
        Ok(Self { parts })
    }

    /// The title with each placeholder shown; `None` when a value it names
    /// is not in the call.
    pub(crate) fn render(&self, call: &Call) -> Option<String> {
        let mut title = String::new();
        for part in &self.parts {
            match part {
                Part::Text(text) => title += text,
                Part::Chain => title += &call.chain_name(&call.chain_of(None)),
                Part::Value { path, name } => title += &call.show(path, *name)?,
            }
        }
        Some(title)
    }
}

/// What placeholder `name` shows.
fn placeholder(name: &str, fields: &Fields) -> Result<Part, String> {
    if name == "chain" {
        if fields.tool && fields.chain_slot().is_none() {
            return Err("needs a field marked #[aomi(chain)]".into());
        }
        return Ok(Part::Chain);
    }
    if name.is_empty() || name.contains('{') {
        return Err("names nothing".into());
    }
    let (path, full) = match (fields.slot(name), name.strip_suffix(".name")) {
        (None, Some(path)) => (path, true),
        _ => (name, false),
    };
    if fields.ambiguous.iter().any(|a| a == path) {
        return Err("names both an argument and an account".into());
    }
    if path.starts_with("result.") && !fields.outputs {
        return Err("names an output; only reads have outputs".into());
    }
    let slot = fields.slot(path).ok_or("is not one of its values")?;
    match (&slot.role, full) {
        (Some(Role::Address | Role::Token { .. }), _) => {}
        (_, true) => return Err(format!("is not a token: {path} is {}", slot.declared)),
        (Some(_), false) => {}
        (None, false) if matches!(slot.kind, Kind::Uint { .. } | Kind::Number) => {
            return Err(format!(
                "is a number bound to no token: bind it with [onchain.<label>.amounts] {path} = \"<token argument>\" or #[aomi(amount = \"<token field>\")]"
            ));
        }
        (None, false) => {
            return Err(format!(
                "is {}; a title shows addresses, tokens, amounts bound to a token, chains and wallets",
                slot.declared
            ));
        }
    }
    Ok(Part::Value {
        path: path.to_owned(),
        name: full,
    })
}

/// One call to render: its values and what the host knows.
pub(crate) struct Call<'a> {
    pub fields: &'a Fields,
    /// The inputs by name; a tuple or struct as an object.
    pub inputs: &'a Value,
    pub outputs: Option<&'a Value>,
    /// The call's chain.
    pub chain: &'a str,
    /// The contract called, never a chip.
    pub called: Option<&'a str>,
    pub lookup: &'a dyn Lookup,
}

/// What an address is to the person.
enum Seen {
    Wallet(String),
    Token(Token),
    Contract(String),
    Unknown,
}

impl Call<'_> {
    /// The title and chips, `template` when there is one.
    pub(crate) fn display(&self, template: Option<&Template>) -> Display {
        Display {
            title: template.and_then(|t| t.render(self)),
            chips: self.chips(),
        }
    }

    fn value(&self, path: &str) -> Option<&Value> {
        let (mut at, rest) = match path.strip_prefix("result.") {
            Some(rest) => (self.outputs?, rest),
            None => (self.inputs, path),
        };
        for key in rest.split('.') {
            at = at.get(key)?;
        }
        (!at.is_null()).then_some(at)
    }

    fn text(&self, path: &str) -> Option<String> {
        match self.value(path)? {
            Value::String(text) => Some(text.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }

    fn chain_name(&self, chain: &str) -> String {
        (self.lookup.chain_name(chain)).unwrap_or_else(|| chain.to_owned())
    }

    /// The chain a tool's field `chain` names, else the call's.
    fn chain_of(&self, chain: Option<&str>) -> String {
        let field = chain.map(str::to_owned).or_else(|| {
            let slot = self.fields.chain_slot().filter(|_| self.fields.tool)?;
            Some(slot.path.clone())
        });
        (field.and_then(|path| self.text(&path))).unwrap_or_else(|| self.chain.to_owned())
    }

    /// The chain of the value at `path`: its token's chain field, or the call's.
    fn chain_at(&self, path: &str) -> String {
        match &self.fields.slot(path).and_then(|s| s.role.clone()) {
            Some(Role::Token { chain }) => self.chain_of(chain.as_deref()),
            _ => self.chain_of(None),
        }
    }

    fn seen(&self, chain: &str, address: &str) -> Seen {
        let lookup = self.lookup;
        if let Some(name) = lookup.wallet(chain, address) {
            Seen::Wallet(name)
        } else if let Some(token) = lookup.token(chain, address) {
            Seen::Token(token)
        } else if let Some(name) = lookup.contract(chain, address) {
            Seen::Contract(name)
        } else {
            Seen::Unknown
        }
    }

    /// A tool token's address and facts: by address, or by a symbol the
    /// host vouches for. `(text, None)` for a symbol it does not.
    fn token_at(&self, path: &str) -> Option<(String, Option<Token>)> {
        let value = self.text(path)?;
        let chain = self.chain_at(path);
        if let Some((address, token)) = self.lookup.token_by_symbol(&chain, &value)
            && !looks_like_address(&value)
        {
            return Some((address, Some(token)));
        }
        let token = self.lookup.token(&chain, &value);
        Some((value, token))
    }

    /// Placeholder `path` as text.
    fn show(&self, path: &str, full: bool) -> Option<String> {
        let slot = self.fields.slot(path)?;
        let chain = self.chain_at(path);
        Some(match slot.role.as_ref()? {
            Role::Address => {
                let address = self.text(path)?;
                match self.seen(&chain, &address) {
                    Seen::Token(token) if full => token.name,
                    Seen::Token(token) => token.symbol,
                    Seen::Wallet(name) | Seen::Contract(name) => name,
                    Seen::Unknown => short_address(&address),
                }
            }
            Role::Token { .. } => match self.token_at(path)? {
                (_, Some(token)) if full => token.name,
                (_, Some(token)) => token.symbol,
                (text, None) if looks_like_address(&text) => short_address(&text),
                (text, None) => format!("\"{}\"", clip(&text, 16)),
            },
            Role::Amount { .. } => self.amount(slot)?.0,
            Role::Chain => self.chain_name(&self.text(path)?),
            Role::Wallet => {
                let address = self.text(path)?;
                (self.lookup.wallet(&chain, &address)).unwrap_or_else(|| short_address(&address))
            }
        })
    }

    /// The token an amount is of: its chain, its address (`None` for the
    /// native coin) and its facts.
    fn amount_token(&self, token: &str) -> Option<(String, Option<String>, Option<Token>)> {
        if token == NATIVE {
            let chain = self.chain_of(None);
            let facts = self.lookup.native(&chain);
            return Some((chain, None, facts));
        }
        let chain = self.chain_at(token);
        match self.fields.slot(token)?.role {
            Some(Role::Token { .. }) => {
                let (address, facts) = self.token_at(token)?;
                Some((chain, Some(address), facts))
            }
            _ => {
                let address = self.text(token)?;
                let facts = self.lookup.token(&chain, &address);
                Some((chain, Some(address), facts))
            }
        }
    }

    /// An amount as shown, with its chip.
    fn amount(&self, slot: &Slot) -> Option<(String, Chip)> {
        let Some(Role::Amount { token, raw }) = &slot.role else {
            return None;
        };
        let (chain, address, facts) = self.amount_token(token)?;
        let decimals = (facts.as_ref().map(|t| t.decimals))
            .or_else(|| self.lookup.decimals(&chain, address.as_deref()?));
        let text = self.text(&slot.path)?;
        let (shown, decimals) = match (raw, decimals) {
            (false, _) => (whole(&text)?, decimals),
            (true, Some(decimals)) => {
                let units = U256::from_str_radix(&text, 10).ok()?;
                match &slot.kind {
                    Kind::Uint { max } if units == *max => ("all".to_owned(), Some(decimals)),
                    _ => (format_amount(units, decimals), Some(decimals)),
                }
            }
            (true, None) => (U256::from_str_radix(&text, 10).ok()?.to_string(), None),
        };
        let chip = Chip::Amount {
            chain,
            address,
            amount: shown.clone(),
            decimals,
            token: facts,
        };
        Some((shown, chip))
    }

    /// The chips of every typed value: amounts, then tokens, contracts and
    /// wallets, each once; never the called contract or an unknown address.
    fn chips(&self) -> Vec<Chip> {
        let mut chips: Vec<Chip> = Vec::new();
        let mut amounts_of = Vec::new();
        for slot in &self.fields.slots {
            if let Some((_, chip)) = self.amount(slot) {
                if let Chip::Amount {
                    chain,
                    address: Some(address),
                    ..
                } = &chip
                {
                    amounts_of.push((chain.clone(), address.to_lowercase()));
                }
                chips.push(chip);
            }
        }
        let covered = |chain: &str, address: &str| {
            amounts_of
                .iter()
                .any(|(c, a)| c == chain && *a == address.to_lowercase())
        };
        for slot in &self.fields.slots {
            let chain = self.chain_at(&slot.path);
            let chip = match &slot.role {
                Some(Role::Address) => {
                    let Some(address) = self.text(&slot.path) else {
                        continue;
                    };
                    if self
                        .called
                        .is_some_and(|c| c.eq_ignore_ascii_case(&address))
                    {
                        continue;
                    }
                    match self.seen(&chain, &address) {
                        Seen::Token(_) if covered(&chain, &address) => continue,
                        Seen::Token(token) => Chip::Token {
                            chain,
                            address,
                            token: Some(token),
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
                        Seen::Unknown => continue,
                    }
                }
                Some(Role::Token { .. }) => match self.token_at(&slot.path) {
                    Some((address, _)) if covered(&chain, &address) => continue,
                    Some((address, token)) if token.is_some() || looks_like_address(&address) => {
                        Chip::Token {
                            chain,
                            address,
                            token,
                        }
                    }
                    _ => continue,
                },
                Some(Role::Wallet) => {
                    let Some(address) = self.text(&slot.path) else {
                        continue;
                    };
                    let name = self.lookup.wallet(&chain, &address);
                    Chip::Wallet {
                        name: name.unwrap_or_else(|| short_address(&address)),
                        chain,
                        address,
                    }
                }
                _ => continue,
            };
            if !chips.contains(&chip) {
                chips.push(chip);
            }
        }
        let rank = |chip: &Chip| match chip {
            Chip::Amount { .. } => 0,
            Chip::Token { .. } => 1,
            Chip::Contract { .. } => 2,
            Chip::Wallet { .. } => 3,
        };
        chips.sort_by_key(rank);
        chips
    }
}

/// `units` of a token with `decimals`: whole part grouped by thousands, at
/// most six decimals, trailing zeros dropped; `<0.000001` for dust.
pub fn format_amount(units: U256, decimals: u8) -> String {
    let scale = U256::from(10u8).pow(U256::from(decimals));
    let (whole, frac) = (units / scale, units % scale);
    let mut frac = format!("{frac:0>width$}", width = usize::from(decimals));
    frac.truncate(6);
    let frac = frac.trim_end_matches('0');
    if whole.is_zero() && frac.is_empty() && !units.is_zero() {
        return format!("<0.{}1", "0".repeat(usize::from(decimals.min(6)) - 1));
    }
    let whole = group(&whole.to_string());
    match frac.is_empty() {
        true => whole,
        false => format!("{whole}.{frac}"),
    }
}

/// A tool's whole-token amount as shown: a plain decimal, grouped, at most
/// six decimals.
fn whole(text: &str) -> Option<String> {
    let (int, frac) = text.trim().split_once('.').unwrap_or((text.trim(), ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if int.is_empty() && frac.is_empty() || !digits(int) || !digits(frac) {
        return None;
    }
    let int = match int.trim_start_matches('0') {
        "" => "0",
        int => int,
    };
    let frac = frac.get(..6).unwrap_or(frac).trim_end_matches('0');
    Some(match frac.is_empty() {
        true => group(int),
        false => format!("{}.{frac}", group(int)),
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

/// An address as a title shows an unknown one: `0x8335…2913`, `EPjF…Dt1v`.
pub fn short_address(address: &str) -> String {
    let head = if address.starts_with("0x") { 6 } else { 4 };
    match address.char_indices().nth(head + 4) {
        Some(_) => {
            let tail = address.len() - 4;
            format!("{}…{}", &address[..head], &address[tail..])
        }
        None => address.to_owned(),
    }
}

/// Whether `text` is an EVM address or base58 of 32 bytes.
fn looks_like_address(text: &str) -> bool {
    use aomi_sandbox::Family;
    crate::onchain::is_address(Family::Evm, text) || crate::onchain::is_address(Family::Svm, text)
}

/// At most `max` characters of `text`, with `…` when cut.
fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// The titles a package's tools carry, from `[tools.<name>]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolDisplay {
    pub title: Option<String>,
    /// Path of a monochrome SVG in the bundle.
    pub icon: Option<String>,
    /// The field whose value is all that differs between rows the host may
    /// fold into one.
    pub group: Option<String>,
}

/// Checks a tool's `x-aomi` fields, and its `title` and `group` against
/// them: what the release check runs on each tool.
pub fn check_tool(schema: &Value, display: &ToolDisplay) -> Result<(), String> {
    let fields = Fields::of_tool(schema)?;
    if let Some(title) = &display.title {
        Template::compile(title, &fields).map_err(|e| format!("title {title:?}: {e}"))?;
    }
    if let Some(group) = &display.group
        && (group.starts_with("result.") || fields.slot(group).is_none())
    {
        return Err(format!("group {group} is not one of its fields"));
    }
    Ok(())
}

/// A tool call's display: `title` (its `[tools.<name>] title`) rendered
/// with its arguments and its `data` result, and the chips of its typed
/// fields. `schema` is the tool's stored schema.
pub fn tool_display(
    schema: &Value,
    title: Option<&str>,
    args: &Value,
    result: Option<&Value>,
    chain: &str,
    lookup: &dyn Lookup,
) -> Display {
    let Ok(fields) = Fields::of_tool(schema) else {
        return Display::default();
    };
    let template = title.and_then(|t| Template::compile(t, &fields).ok());
    let call = Call {
        fields: &fields,
        inputs: args,
        outputs: result,
        chain,
        called: None,
        lookup,
    };
    call.display(template.as_ref())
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
                    path: (*path).to_owned(),
                    declared: format!("{kind:?}"),
                    kind: kind.clone(),
                    role: role.clone(),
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
                "solana" => Some("Solana".into()),
                _ => None,
            }
        }
        fn wallet(&self, _: &str, address: &str) -> Option<String> {
            (address == WALLET).then(|| "Rabby".into())
        }
        fn token(&self, _: &str, address: &str) -> Option<Token> {
            address.eq_ignore_ascii_case(USDC).then(usdc)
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
        fn decimals(&self, _: &str, _: &str) -> Option<u8> {
            None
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

    fn render(fields: &Fields, title: &str, inputs: Value) -> Display {
        let template = Template::compile(title, fields).unwrap();
        let call = Call {
            fields,
            inputs: &inputs,
            outputs: None,
            chain: "base",
            called: Some(USDC),
            lookup: &Host,
        };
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
                    decimals: Some(6),
                    token: Some(usdc()),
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
                .any(|c| matches!(c, Chip::Amount { amount, .. } if amount == "all"))
        );
        assert!(
            shown
                .chips
                .iter()
                .any(|c| matches!(c, Chip::Wallet { name, .. } if name == "Rabby"))
        );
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
        let error = |title: &str| Template::compile(title, &fields).unwrap_err();
        assert!(error("{token} approval").contains("start with a word"));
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
        let message = Template::compile("Send {amount}", &unbound).unwrap_err();
        assert!(message.contains("bound to no token"), "{message}");
        assert!(Template::compile("Approve {token.name} on {chain}", &fields).is_ok());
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
    fn amounts_format_with_decimals() {
        let f = |units: u128, d| format_amount(U256::from(units), d);
        assert_eq!(f(1_500_000, 6), "1.5");
        assert_eq!(f(1_234_567_890_000, 6), "1,234,567.89");
        assert_eq!(f(1, 6), "0.000001");
        assert_eq!(f(1, 18), "<0.000001");
        assert_eq!(f(1, 2), "0.01");
        assert_eq!(f(0, 6), "0");
        assert_eq!(f(42, 0), "42");
        assert_eq!(whole("0012.5000").as_deref(), Some("12.5"));
        assert_eq!(whole("1e5"), None);
        assert_eq!(short_address(USDC), "0x8335…2913");
        assert_eq!(
            short_address("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
            "EPjF…Dt1v"
        );
    }

    fn swap_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "chain_id": { "type": "integer", X_AOMI: "chain" },
                "token_in": { "type": "string", X_AOMI: { "token": "chain_id" } },
                "token_out": { "type": "string", X_AOMI: { "token": "chain_id" } },
                "amount_in": { "type": "string", X_AOMI: { "amount": "token_in" } },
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

    #[test]
    fn tool_titles_use_their_annotated_fields() {
        let schema = swap_schema();
        let title = "Swap {amount_in} {token_in} for {token_out}";
        check_tool(
            &schema,
            &ToolDisplay {
                title: Some(title.into()),
                icon: None,
                group: Some("wallet".into()),
            },
        )
        .unwrap();
        let args = json!({ "chain_id": 8453, "token_in": "USDC", "token_out": "PEPE", "amount_in": "0.4600", "wallet": WALLET });
        let shown = tool_display(&schema, Some(title), &args, None, "8453", &Host);
        assert_eq!(shown.title.as_deref(), Some("Swap 0.46 USDC for \"PEPE\""));
        assert!(
            matches!(&shown.chips[0], Chip::Amount { amount, address: Some(a), .. } if amount == "0.46" && a == USDC)
        );
        assert!(matches!(shown.chips.last(), Some(Chip::Wallet { name, .. }) if name == "Rabby"));
        let result = json!({ "amount_out": "2000000" });
        let args =
            json!({ "chain_id": 8453, "token_in": "PEPE", "token_out": USDC, "amount_in": "5" });
        let shown = tool_display(
            &schema,
            Some("Get {result.amount_out} {token_out} on {chain}"),
            &args,
            Some(&result),
            "1",
            &Host,
        );
        assert_eq!(shown.title.as_deref(), Some("Get 2 USDC on Base"));
    }

    #[test]
    fn tool_annotations_are_checked() {
        let refuse = |patch: Value, message: &str| {
            let mut schema = swap_schema();
            for (field, meta) in patch.as_object().unwrap() {
                schema["properties"][field][X_AOMI] = meta.clone();
            }
            let error = check_tool(&schema, &ToolDisplay::default()).unwrap_err();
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
        let mut nested = swap_schema();
        nested["properties"]["route"] = json!({ "type": "object", "properties": { "via": { "type": "string", X_AOMI: "token" } } });
        assert!(
            check_tool(&nested, &ToolDisplay::default())
                .unwrap_err()
                .contains("route.properties.via")
        );
        let mut root = swap_schema();
        root[X_AOMI]["extra"] = json!(1);
        assert!(
            check_tool(&root, &ToolDisplay::default())
                .unwrap_err()
                .contains("only the result schema")
        );
        let schema = swap_schema();
        let title = |t: &str| {
            check_tool(
                &schema,
                &ToolDisplay {
                    title: Some(t.into()),
                    ..ToolDisplay::default()
                },
            )
        };
        assert!(
            title("Swap {slippage_bps}")
                .unwrap_err()
                .contains("bound to no token")
        );
        assert!(title("Swap on {chain}").is_ok());
        let group = check_tool(
            &schema,
            &ToolDisplay {
                group: Some("result.amount_out".into()),
                ..ToolDisplay::default()
            },
        );
        assert!(group.unwrap_err().contains("group"));
        let plain = json!({ "type": "object", "properties": { "q": { "type": "string" } } });
        let chain = check_tool(
            &plain,
            &ToolDisplay {
                title: Some("Search on {chain}".into()),
                ..ToolDisplay::default()
            },
        );
        assert!(chain.unwrap_err().contains("#[aomi(chain)]"));
    }
}
