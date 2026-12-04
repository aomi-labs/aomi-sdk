//! Contract facts (D2): the `[onchain.<label>]` sections of `aomi.toml`,
//! each beside its interface file (D3), and the one `descriptor.json` they
//! compile to at pack time. Everything downstream reads the descriptor.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use crate::guards::package::{Spender, TableAction, TokenStandard};
use crate::guards::svm::SvmAction;
use crate::guards::{ArgCheck, Catalogue, PackageGuards, SupportedAction};
use alloy_dyn_abi::{DynSolType, DynSolValue, Specifier};
use alloy_json_abi::{Function, JsonAbi, Param, StateMutability};
use alloy_primitives::U256;
use alloy_primitives::utils::format_ether;
use aomi_idl::Idl;
use aomi_sandbox::{Chain, Family};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::display::{
    self as show, ACCOUNT, Call, Display, Fields, Grammar, Key, Lookup, NATIVE, Role, Template,
    plain_name,
};
use crate::vocabulary::{CHAINS, NATIVE_COINS, wildcard_family, word};

pub(crate) const DESCRIPTOR: &str = "descriptor.json";

/// One `[onchain.<label>]`: a contract with `abi/<label>.json` or a program
/// with `idl/<label>.json`. An entry that is only an address, such as a token
/// another entry's `approval_spender` names, needs no interface file.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    /// The deployment on each chain, by chain name.
    pub address: BTreeMap<String, String>,
    /// The functions or instructions the package stages. An overloaded
    /// function is written with its full signature.
    #[serde(default)]
    pub write: Vec<String>,
    /// The tokens this contract may be approved for: `true`, or by standard
    /// the labels of `[onchain]` entries.
    #[serde(default)]
    pub approval_spender: Approvals,
    /// The writes that may carry native value.
    #[serde(default)]
    pub native_value: Vec<String>,
    /// Money checks: per write, an argument or account (or the position of
    /// an unnamed argument, or a tuple field as `arg.field`) and what it
    /// must be. A broken check refuses the call.
    #[serde(default)]
    pub check: BTreeMap<String, BTreeMap<String, Expect>>,
    /// EVM-only checks that warn instead of refusing.
    #[serde(default)]
    pub warn: BTreeMap<String, BTreeMap<String, Expect>>,
    /// A builtin evaluator for calls `check` cannot cover:
    /// `builtin/evm/<protocol>` or `builtin/svm/<protocol>`.
    pub verify: Option<String>,
    /// The title a person sees for a write or a read (Solana: an account
    /// type the program owns), a few words such as `"Supply {amount}
    /// {asset}"` (CONTRACT.md §17). Unset, a write's title is the package
    /// and the function.
    #[serde(default)]
    pub title: BTreeMap<String, String>,
    /// The contract's name in titles and chips, at most 32 characters, such
    /// as `"Aave pool"`.
    pub name: Option<String>,
    /// Path of a monochrome SVG for the contract, checked as the package
    /// icon is; the package icon when unset.
    pub icon: Option<String>,
    /// The entry is a token: `"aomi/tokens"`, whose release names it, or
    /// its own facts when the package's protocol issues it.
    pub token: Option<TokenEntry>,
    /// Solana: a plain account the agent reads, such as a market; no IDL.
    #[serde(default)]
    pub account: bool,
    /// Integer arguments shown as amounts: each, or a read's
    /// `result.<output>`, to the token argument whose decimals it uses, or
    /// `native`. A binding applies to each write and read that has both.
    #[serde(default)]
    pub amounts: BTreeMap<String, String>,
    /// The tokens an array argument's elements are amounts of, in order
    /// (`["dai", "usdc", "usdt"]`, a Curve pool's coins): `[onchain]` labels
    /// deployed on each chain of `address`. `amounts` names them as
    /// `"tokens[]"` (element by element) or `"tokens[<index argument>]"`.
    #[serde(default)]
    pub tokens: Vec<String>,
}

/// The package that names the tokens many packages use; a `token` entry
/// pointing to it takes its symbol, name, decimals and icon from there.
pub const TOKEN_REGISTRY: &str = "aomi/tokens";

/// What `token` says about an `[onchain]` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum TokenEntry {
    /// `"aomi/tokens"`.
    Registry(String),
    Own(OwnToken),
}

/// A token the package's protocol issues.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OwnToken {
    /// The ticker, at most 16 characters without spaces: `aUSDC`.
    pub symbol: String,
    /// At most 40 characters: `Aave USDC`.
    pub name: String,
    /// One number, or one per chain of `address`. The descriptor always
    /// has them per chain.
    pub decimals: Decimals,
    /// Path of a monochrome SVG, checked as the package icon is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The `[onchain]` label of the token it is a receipt for (aUSDC:
    /// `usdc`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underlying: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Decimals {
    All(u8),
    PerChain(BTreeMap<String, u8>),
}

impl Decimals {
    /// The decimals on `chain`.
    pub fn on(&self, chain: &str) -> Option<u8> {
        match self {
            Self::All(n) => Some(*n),
            Self::PerChain(each) => each.get(chain).copied(),
        }
    }
}

/// The tokens a release of [`TOKEN_REGISTRY`] declares, one per chain and
/// address: what the release check holds other packages' `token` entries
/// against (CONTRACT.md §17), with the native coins of
/// [`NATIVE_COINS`](crate::vocabulary::NATIVE_COINS). The Manager builds it
/// from the registry's live verified release ([`TokenRegistry::of`]), as
/// `aomi-build-core check --tokens` does from a local one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TokenRegistry {
    /// By chain and address (an EVM one in lower case).
    tokens: BTreeMap<(String, String), Listed>,
}

/// One token of the registry.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Listed {
    symbol: String,
    name: String,
    decimals: u8,
}

/// An address as the registry keys it: an EVM one in lower case.
fn registry_key(chain: &str, family: Family, address: &str) -> (String, String) {
    let address = match family {
        Family::Evm => address.to_ascii_lowercase(),
        Family::Svm => address.to_owned(),
    };
    (chain.to_owned(), address)
}

impl TokenRegistry {
    /// The registry the own tokens of `descriptor`, the registry release's,
    /// make: one symbol, name and decimals per chain and address, an error
    /// when two entries give one address different facts.
    pub fn of(descriptor: &Descriptor) -> Result<Self, String> {
        let mut registry = Self::default();
        for (label, d) in &descriptor.contracts {
            let Some(TokenEntry::Own(own)) = &d.token else {
                continue;
            };
            for (chain, address) in &d.address {
                let decimals = (own.decimals.on(chain))
                    .ok_or_else(|| format!("[onchain.{label}] token: no decimals on {chain}"))?;
                let listed = Listed {
                    symbol: own.symbol.clone(),
                    name: own.name.clone(),
                    decimals,
                };
                let key = registry_key(chain, d.family, address);
                match registry.tokens.get(&key) {
                    Some(other) if *other != listed => {
                        return Err(format!(
                            "[onchain.{label}] token: {address} on {chain} is also {} ({}, {} decimals)",
                            other.symbol, other.name, other.decimals
                        ));
                    }
                    _ => registry.tokens.insert(key, listed),
                };
            }
        }
        Ok(registry)
    }

    /// Whether it lists no token deployment.
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }
}

impl Descriptor {
    /// Package `id`'s token entries against `registry`: each `"aomi/tokens"`
    /// reference is a registry token at its address on each of its chains;
    /// an own token at a registry address is exactly that token (symbol,
    /// name and decimals), and elsewhere neither its symbol nor its name
    /// reads as (or looks like) a registry token's symbol or name, or the
    /// native coin's, on that chain. The registry's own release is not held
    /// against itself.
    pub fn check_tokens(&self, id: &str, registry: &TokenRegistry) -> Result<(), String> {
        if id == TOKEN_REGISTRY {
            return Ok(());
        }
        for (label, d) in &self.contracts {
            let Some(token) = &d.token else {
                continue;
            };
            for (chain, address) in &d.address {
                let listed = registry.tokens.get(&registry_key(chain, d.family, address));
                let own = match token {
                    TokenEntry::Registry(_) if listed.is_some() => continue,
                    TokenEntry::Registry(_) => {
                        return Err(format!(
                            "[onchain.{label}] token \"{TOKEN_REGISTRY}\": {TOKEN_REGISTRY} has no token at {address} on {chain}"
                        ));
                    }
                    TokenEntry::Own(own) => own,
                };
                if let Some(listed) = listed {
                    let facts = (&own.symbol, &own.name, own.decimals.on(chain));
                    if facts == (&listed.symbol, &listed.name, Some(listed.decimals)) {
                        continue;
                    }
                    return Err(format!(
                        "[onchain.{label}] token: {address} on {chain} is {TOKEN_REGISTRY}'s {} ({}, {} decimals); write token = \"{TOKEN_REGISTRY}\"",
                        listed.symbol, listed.name, listed.decimals
                    ));
                }
                let tokens = (registry.tokens.iter())
                    .filter(|((on, _), _)| on == chain)
                    .map(|((_, at), t)| (t.symbol.as_str(), t.name.as_str(), Some(at.as_str())));
                let native = (NATIVE_COINS.iter())
                    .filter(|(on, ..)| on == chain)
                    .map(|(_, symbol, name)| (*symbol, *name, None));
                for (symbol, name, at) in tokens.chain(native) {
                    let claims = [&own.symbol, &own.name]
                        .iter()
                        .any(|own| read_alike(own, symbol) || read_alike(own, name));
                    if !claims {
                        continue;
                    }
                    let what = match at {
                        Some(at) => format!(
                            "{TOKEN_REGISTRY}'s {symbol} ({name}) on {chain}, which is at {at}"
                        ),
                        None => format!("{chain}'s native coin {symbol} ({name})"),
                    };
                    return Err(format!(
                        "[onchain.{label}] token {} ({}) reads as {what}",
                        own.symbol, own.name
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Whether two symbols or names read alike: their letters and digits in
/// capitals the same, `0` as O, or the same once ASCII look-alikes fold
/// (`l`, `1`, `|` as I; `rn` as m, `vv` as w, `cl` as d).
fn read_alike(a: &str, b: &str) -> bool {
    let plain = |text: &str| -> String {
        (text.chars())
            .filter(char::is_ascii_alphanumeric)
            .map(|c| match c.to_ascii_uppercase() {
                '0' => 'O',
                c => c,
            })
            .collect()
    };
    let folded = |text: &str| {
        let text = text
            .replace("rn", "m")
            .replace("vv", "w")
            .replace("cl", "d");
        plain(&text.replace(['l', '1', '|'], "I"))
    };
    !plain(a).is_empty() && (plain(a) == plain(b) || folded(a) == folded(b))
}

/// The tokens a contract may be approved for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Approvals {
    /// `true`: any ERC-20 Aomi's catalogue has on the chain.
    Known(bool),
    Tokens(Tokens),
}

/// Token labels by standard. A token counts on the chains it has an address
/// on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tokens {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub erc20: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub erc721: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub erc1155: Vec<String>,
}

impl Default for Approvals {
    fn default() -> Self {
        Self::Known(false)
    }
}

impl Approvals {
    /// Each standard and token label; no label is any known ERC-20.
    fn each(&self) -> Vec<(TokenStandard, Option<&str>)> {
        match self {
            Self::Known(false) => Vec::new(),
            Self::Known(true) => vec![(TokenStandard::Erc20, None)],
            Self::Tokens(tokens) => [
                (TokenStandard::Erc20, &tokens.erc20),
                (TokenStandard::Erc721, &tokens.erc721),
                (TokenStandard::Erc1155, &tokens.erc1155),
            ]
            .into_iter()
            .flat_map(|(standard, labels)| labels.iter().map(move |l| (standard, Some(l.as_str()))))
            .collect(),
        }
    }
}

/// What a checked argument must be: `"$wallet"`, `"$<label>"` (that
/// contract on the same chain), `"$nonzero"`, an exact value, or a list of
/// these, any one of which will do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Expect {
    Text(String),
    Integer(i64),
    Bool(bool),
    /// Before `TokenOwner`, which serde would also read from a one-item list.
    Any(Vec<Expect>),
    /// Solana: a token account whose owner is `$wallet` or `$<label>`.
    TokenOwner(TokenOwner),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenOwner {
    pub token_owner: String,
}

/// `descriptor.json`: every `[onchain]` contract resolved against its
/// interface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Descriptor {
    pub contracts: BTreeMap<String, Deployment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deployment {
    pub family: Family,
    /// The interface file's path in the bundle; an address-only entry has
    /// none.
    pub interface: Option<String>,
    /// By chain name; EVM addresses lowercased.
    pub address: BTreeMap<String, String>,
    pub approval_spender: Approvals,
    /// The builtin evaluator id, `evm/<protocol>` or `svm/<protocol>`.
    pub verify: Option<String>,
    /// EVM view and pure functions, by canonical signature.
    pub reads: Vec<String>,
    /// Each read's arguments as the ABI declares them. For the guidance only,
    /// so `descriptor.json` leaves them out; rows stored before have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_args: Vec<Vec<Value>>,
    pub writes: Vec<Write>,
    /// Solana: the IDL's type definitions, which write args may name. For
    /// the review only, so `descriptor.json` leaves them out.
    pub types: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its icon's path in the bundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Own token decimals are per chain here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<TokenEntry>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub account: bool,
    /// As written in `amounts`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub amounts: BTreeMap<String, String>,
    /// `tokens` as addresses, by chain.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tokens: BTreeMap<String, Vec<String>>,
    /// The titles of reads, by canonical signature (EVM) or account type
    /// (Solana), as written in `title`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub read_titles: BTreeMap<String, String>,
    /// Each read's outputs as the ABI declares them. For display only, so
    /// `descriptor.json` leaves them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_outputs: Vec<Vec<Value>>,
    /// Solana: the IDL's account types, `{ name, type }` with the struct
    /// resolved. For display only, so `descriptor.json` leaves them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<Value>,
    /// What the display reads of the fields above, resolved once. Never
    /// stored.
    #[serde(skip)]
    resolved: Resolved,
}

/// What the display reads of a deployment: each write's, read's and
/// account type's values with their `amounts` bound, and its title
/// compiled as stored. Resolved once, at the release check (a stored
/// deployment: at its first display), and reused by every render while
/// the deployment still reads as it was resolved.
#[derive(Clone, Debug, Default)]
struct Resolved(OnceLock<Shown>);

/// Built from the deployment, so two deployments alike resolve alike.
impl PartialEq for Resolved {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Resolved {}

/// Each view with what it was resolved from, found by its function's
/// identity, never by position: a caller may reorder, drop or edit the
/// public vectors of the deployment it owns.
#[derive(Clone, Debug)]
struct Shown {
    /// What every view below was resolved against.
    basis: Basis,
    /// By selector (discriminator) and name.
    writes: Vec<Entry<Write>>,
    /// By canonical signature: its arguments, outputs and title.
    reads: Vec<Entry<ReadSource>>,
    /// By name: its type and title.
    accounts: Vec<Entry<(Value, Option<String>)>>,
}

/// A read as its view reads it: signature, arguments, outputs, title.
type ReadSource = (String, Vec<Value>, Vec<Value>, Option<String>);

/// The deployment-wide fields every view reads.
#[derive(Clone, Debug)]
struct Basis {
    family: Family,
    types: Vec<Value>,
    amounts: BTreeMap<String, String>,
    listed: usize,
}

/// One view and the entry it was resolved from. Each entry resolves on
/// its own, so a broken one (a stored release packed before pack checked
/// every type) hides no other.
#[derive(Clone, Debug)]
struct Entry<S> {
    source: S,
    view: Result<View, String>,
}

/// One write's, read's or account type's values and title.
#[derive(Clone, Debug)]
struct View {
    fields: Fields,
    title: Option<Template>,
}

impl View {
    /// `fields` and `title` compiled as stored.
    fn new(fields: Fields, title: Option<&String>) -> Self {
        Self {
            title: title.and_then(|t| Template::stored(t, &fields)),
            fields,
        }
    }
}

/// `entry`'s view while its source is `current`'s; else `fresh`.
fn cached<'a, S>(
    entry: Option<&'a Entry<S>>,
    current: impl FnOnce(&S) -> bool,
    fresh: impl FnOnce() -> Result<View, String>,
) -> Result<Cow<'a, View>, String> {
    match entry {
        Some(entry) if current(&entry.source) => (entry.view.as_ref())
            .map(Cow::Borrowed)
            .map_err(Clone::clone),
        _ => fresh().map(Cow::Owned),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Write {
    /// As written in `write`.
    pub name: String,
    /// The canonical signature (EVM) or the instruction name (Solana).
    pub signature: String,
    /// `0x` hex: the selector (EVM) or the discriminator (Solana).
    pub selector: String,
    /// The arguments as the interface declares them: ABI inputs or IDL
    /// args. For the review only, so `descriptor.json` leaves them out.
    pub args: Vec<Value>,
    pub native_value: bool,
    pub checks: Vec<Check>,
    /// As written in `title`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Solana: the instruction's accounts by name, in order. For display
    /// only, so `descriptor.json` leaves them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    /// As written in `check` or `warn`.
    pub name: String,
    pub at: Position,
    /// Tuple fields below the argument, by position.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<usize>,
    pub expect: Expect,
    /// `Warn` when written in `warn`.
    #[serde(default, skip_serializing_if = "TableAction::is_block")]
    pub action: TableAction,
}

/// Where a checked value sits in the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    Arg(usize),
    Account(usize),
}

/// A write found in the interface, with what its checks can name.
struct Found {
    signature: String,
    selector: String,
    payable: bool,
    args: Vec<Value>,
    slots: Vec<Slot>,
    /// EVM: the inputs, for tuple fields.
    params: Vec<Param>,
}

/// An argument, tuple field or account a check can name.
#[derive(Clone)]
struct Slot {
    name: String,
    at: Position,
    path: Vec<usize>,
    kind: Kind,
}

#[derive(Clone)]
enum Kind {
    Evm(DynSolType),
    /// An IDL argument's type: `pubkey` or anything else.
    Svm {
        pubkey: bool,
    },
    Account,
}

enum Interface {
    Abi(JsonAbi),
    Idl(Idl),
}

impl Contract {
    /// The family of the first address key, which every other key must
    /// share; `None` when it is not a chain name.
    fn family(&self) -> Option<Family> {
        let chain = self.address.keys().next()?;
        CHAINS
            .iter()
            .find(|(name, ..)| name == chain)
            .map(|(_, family, _)| *family)
    }

    /// The interface file's path, by the family of its chains.
    pub(crate) fn interface(&self, label: &str) -> Option<String> {
        self.family().map(|family| interface(family, label))
    }

    /// Whether it may go without an interface: it stages and verifies nothing.
    pub(crate) fn address_only(&self) -> bool {
        self.write.is_empty() && self.verify.is_none()
    }

    /// A label for a contract called `name`: `[a-z0-9-]`, `contract` when
    /// nothing is left.
    pub fn label(name: &str) -> String {
        let words: Vec<String> = name
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        match words.join("-").as_str() {
            "" | "wallet" | "nonzero" => "contract".into(),
            label => label.into(),
        }
    }

    /// The `[onchain.<label>]` head with `address`, as a lookup returns it
    /// for an author to paste and `contracts add` writes it.
    pub fn reference(label: &str, address: &BTreeMap<String, String>) -> String {
        let address: Vec<_> = address
            .iter()
            .map(|(chain, address)| format!("{chain} = {address:?}"))
            .collect();
        format!(
            "[onchain.{label}]\naddress = {{ {} }}\n",
            address.join(", ")
        )
    }
}

/// The EVM chain id of the chain called `name`.
fn chain_id(name: &str) -> u64 {
    CHAINS
        .iter()
        .find_map(|(chain, _, id)| (*chain == name).then_some(*id).flatten())
        .unwrap_or_default()
}

/// The Solana cluster of the chain called `name`.
fn cluster(name: &str) -> Option<&'static str> {
    (name == "solana").then_some("mainnet-beta")
}

/// `abi/<label>.json` on EVM, `idl/<label>.json` on Solana.
fn interface(family: Family, label: &str) -> String {
    match family {
        Family::Evm => format!("abi/{label}.json"),
        Family::Svm => format!("idl/{label}.json"),
    }
}

impl Descriptor {
    /// Resolves every contract against its interface file in `members`: the
    /// labels, chains (inside `chains`), addresses, writes, checks and
    /// `verify` are checked here, so a typo fails the build. Titles keep
    /// to `grammar`, the release engine's; under 1.1 no two labels share an
    /// address on a chain.
    pub(crate) fn compile(
        onchain: &BTreeMap<String, Contract>,
        chains: &[String],
        members: &BTreeMap<String, Vec<u8>>,
        grammar: Grammar,
    ) -> Result<Self, String> {
        let mut contracts: BTreeMap<String, Deployment> = BTreeMap::new();
        for (label, contract) in onchain {
            let deployment =
                Deployment::compile(label, contract, onchain, chains, members, grammar)
                    .map_err(|e| format!("[onchain.{label}] {e}"))?;
            let twice = (deployment.address.iter()).find_map(|(chain, address)| {
                let (other, _) = contracts.iter().find(|(_, d)| d.is_at(chain, address))?;
                Some((chain, other))
            });
            if let Some((chain, other)) = twice.filter(|_| grammar == Grammar::V1_1) {
                return Err(format!(
                    "[onchain.{label}] address on {chain} is [onchain.{other}]'s; one label per contract"
                ));
            }
            contracts.insert(label.clone(), deployment);
        }
        Ok(Self { contracts })
    }

    /// What a new release holds besides what reopening a stored one does:
    /// every listed write and account type resolves, whatever the engine,
    /// so signing review can read every instruction's arguments.
    pub(crate) fn check_new(&self) -> Result<(), String> {
        for (label, d) in &self.contracts {
            (d.check_types(true))
                .and_then(|()| d.check_resolves(true))
                .map_err(|e| format!("[onchain.{label}] {e}"))?;
        }
        Ok(())
    }

    /// The file pack writes, its interfaces in `members`: RFC 8785 JSON, so
    /// the same section always packs to the same file, in B1's format.
    pub(crate) fn bytes(&self, members: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
        self.file(members, Format::B1)
    }

    /// Whether `file` is this descriptor as some release wrote it.
    pub(crate) fn written(&self, file: &[u8], members: &BTreeMap<String, Vec<u8>>) -> bool {
        [Format::B1, Format::B2, Format::Listed]
            .into_iter()
            .any(|format| self.file(members, format) == file)
    }

    /// The file in `format`. None has what only the review and display
    /// read: `types`, `read_args`, `read_outputs` and `accounts`.
    fn file(&self, members: &BTreeMap<String, Vec<u8>>, format: Format) -> Vec<u8> {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        for (label, d) in &self.contracts {
            let file = &mut value["contracts"][label];
            if let Some(file) = file.as_object_mut() {
                for key in ["types", "read_args", "read_outputs", "accounts"] {
                    file.remove(key);
                }
            }
            let names: Vec<String> = match format {
                Format::B1 if d.family == Family::Evm => {
                    let abi: JsonAbi = (d.interface.as_ref())
                        .and_then(|path| serde_json::from_slice(&members[path]).ok())
                        .unwrap_or_default();
                    abi.functions().map(|f| f.name.clone()).collect()
                }
                Format::Listed => (d.reads.iter())
                    .chain(d.writes.iter().map(|w| &w.signature))
                    .map(|s| name(s).to_owned())
                    .collect(),
                _ => Vec::new(),
            };
            if !names.is_empty() {
                let reads: Vec<_> = d
                    .reads
                    .iter()
                    .map(
                        |read| match names.iter().filter(|n| *n == name(read)).count() {
                            1 => name(read),
                            _ => read,
                        },
                    )
                    .collect();
                file["reads"] = serde_json::json!(reads);
            }
            let writes = file["writes"].as_array_mut().into_iter().flatten();
            for (file, write) in writes.zip(&d.writes) {
                file.as_object_mut().map(|file| file.remove("accounts"));
                match format {
                    Format::B2 => {
                        file["args"] = (0..write.args.len()).map(|i| arg(&write.args, i)).collect()
                    }
                    _ => {
                        file.as_object_mut().map(|file| file.remove("args"));
                    }
                }
            }
        }
        serde_json_canonicalizer::to_vec(&value).unwrap_or_default()
    }
}

/// How a release wrote `descriptor.json`.
#[derive(Clone, Copy)]
enum Format {
    /// What pack writes: no `args` (the interface they come from is hashed
    /// beside it), and each read by name unless another function of its ABI
    /// has that name.
    B1,
    /// Every read by signature, and each write with its argument names, an
    /// unnamed one by position.
    B2,
    /// The packer after B2: B1's, but each read by name unless another read
    /// or write the contract lists has that name.
    Listed,
}

impl Descriptor {
    /// The guards these contracts compile to (D6): each write is a row, an
    /// EVM one on each chain the contract is deployed on and a Solana one on
    /// each cluster, with its checks and native-value policy. A `verify`
    /// contract's rows add to that builtin evaluator and apply only where
    /// its row is the call's; a write the builtin does not check there
    /// fails the build, listed. Solana checks are `$wallet` accounts and
    /// `token_owner = "$wallet"` so far.
    pub fn guards(
        &self,
        package: &str,
        members: &BTreeMap<String, Vec<u8>>,
        catalogue: &dyn Catalogue,
    ) -> Result<PackageGuards, String> {
        catalogue.load().map_err(|e| e.to_string())?;
        let mut guards = PackageGuards {
            version: Some(PackageGuards::COMPILED),
            ..Default::default()
        };
        let mut unmatched = Vec::new();
        for (label, d) in &self.contracts {
            let guard_id = format!("{package}/{label}");
            // Only an entry without writes has no interface.
            let path = d.interface.as_deref().unwrap_or_default();
            let abi = match d.family {
                Family::Evm if !path.is_empty() => Some(
                    serde_json::from_slice::<JsonAbi>(&members[path])
                        .map_err(|e| format!("{path}: {e}"))?,
                ),
                _ => None,
            };
            let approvals = d.approval_spender.each();
            if d.family == Family::Svm && !approvals.is_empty() {
                return Err(format!(
                    "[onchain.{label}] approval_spender is for EVM contracts"
                ));
            }
            for (standard, token) in approvals {
                for (chain, address) in &d.address {
                    let token = match token.map(|token| self.contracts[token].address.get(chain)) {
                        Some(None) => continue,
                        token => token.flatten(),
                    };
                    let parse = |a: &String| a.parse().map_err(|e| format!("{a}: {e}"));
                    guards.spenders.push(Spender {
                        chain_id: chain_id(chain),
                        spender: parse(address)?,
                        standard,
                        token: token.map(parse).transpose()?,
                    });
                }
            }
            for write in &d.writes {
                let unsupported = |check: &Check| {
                    format!(
                        "[onchain.{label}] check {}.{}: a guard cannot check this yet",
                        write.name, check.name
                    )
                };
                let Some(abi) = &abi else {
                    let (mut signers, mut owned) = (Vec::new(), Vec::new());
                    for check in &write.checks {
                        if !check.action.is_block() {
                            return Err(unsupported(check));
                        }
                        match (check.at, &check.expect) {
                            (Position::Account(i), Expect::Text(text)) if text == "$wallet" => {
                                signers.push(i)
                            }
                            (Position::Account(i), Expect::TokenOwner(owner))
                                if owner.token_owner == "$wallet" =>
                            {
                                owned.push(i)
                            }
                            _ => return Err(unsupported(check)),
                        }
                    }
                    let discriminator = &write.selector[2..];
                    let data = hex::decode(discriminator).map_err(|e| e.to_string())?;
                    for (chain, program) in &d.address {
                        if let Some(verify) = &d.verify
                            && !catalogue.verifies_ix(verify, program, &data)
                        {
                            unmatched.push(format!("{label}.{} on {chain}", write.name));
                            continue;
                        }
                        let cluster = cluster(chain)
                            .ok_or_else(|| format!("[onchain.{label}] {chain} has no cluster"))?;
                        let rows = guards.instructions.entry(cluster.into()).or_default();
                        rows.push(SvmAction {
                            protocol: package.to_owned(),
                            action: write.name.clone(),
                            program_id: program.clone(),
                            discriminator: discriminator.to_owned(),
                            user_signers: signers.clone(),
                            user_token_accounts: owned.clone(),
                            counterparties: Vec::new(),
                            creates: Vec::new(),
                            created_owner: None,
                            created_accounts: Vec::new(),
                            setup: false,
                            guard_id: guard_id.clone(),
                            verify: d.verify.clone(),
                        });
                    }
                    continue;
                };
                let mut function = abi
                    .functions()
                    .find(|f| f.signature() == write.signature)
                    .cloned()
                    .ok_or_else(|| format!("{path}: no {}", write.signature))?;
                function.state_mutability = match write.native_value {
                    true => StateMutability::Payable,
                    false => StateMutability::NonPayable,
                };
                let types = function
                    .inputs
                    .iter()
                    .map(|p| p.resolve())
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?;
                for (chain, address) in &d.address {
                    let mut checks = Vec::new();
                    for check in &write.checks {
                        let Position::Arg(arg) = check.at else {
                            return Err(unsupported(check));
                        };
                        let options = match &check.expect {
                            Expect::Any(options) => options.as_slice(),
                            one => std::slice::from_ref(one),
                        };
                        let expect = (options.iter())
                            .map(|option| match option {
                                Expect::Text(text)
                                    if text == ArgCheck::WALLET || text == ArgCheck::NONZERO =>
                                {
                                    Ok(text.clone())
                                }
                                Expect::Text(text) => Ok(match text.strip_prefix('$') {
                                    Some(label) => self.contracts[label].address[chain].clone(),
                                    None => text.clone(),
                                }),
                                Expect::Integer(n) => Ok(n.to_string()),
                                Expect::Bool(b) => Ok(b.to_string()),
                                Expect::TokenOwner(_) | Expect::Any(_) => Err(unsupported(check)),
                            })
                            .collect::<Result<_, _>>()?;
                        checks.push(ArgCheck {
                            arg,
                            path: check.path.clone(),
                            expect,
                            action: check.action,
                        });
                    }
                    let (chain_id, selector) = (chain_id(chain), &write.selector[2..]);
                    // A blocking check on a shared token would refuse everyone
                    // else's transfers and approvals of it.
                    let blocks = checks.iter().any(|check| check.action.is_block());
                    if blocks && catalogue.shared_transfer(chain_id, address, selector) {
                        return Err(format!(
                            "[onchain.{label}] check {}: Aomi's catalogue has this token on {chain}, so a check here would refuse everyone's transfers of it; remove it",
                            write.name
                        ));
                    }
                    if ["095ea7b3", "87517c45"].contains(&selector)
                        && blocks
                        && catalogue.has_row(chain_id, address, selector)
                    {
                        return Err(format!(
                            "[onchain.{label}] check {}: Aomi's catalogue has this token on {chain}, so a check here would refuse every other approval of it; remove it and declare the spender on its own entry: approval_spender = {{ erc20 = [\"{label}\"] }}",
                            write.name
                        ));
                    }
                    if let Some(verify) = &d.verify
                        && !catalogue.verifies(verify, chain_id, address, selector)
                    {
                        unmatched.push(format!("{label}.{} on {chain}", write.name));
                        continue;
                    }
                    guards.writes.push(SupportedAction {
                        protocol: package.to_owned(),
                        action: write.name.clone(),
                        chain_id,
                        target: address.clone(),
                        selector: selector.to_owned(),
                        min_words: DynSolType::Tuple(types.clone()).minimum_words(),
                        recipient_words: Vec::new(),
                        skill_id: package.to_owned(),
                        guard_id: guard_id.clone(),
                        function: Some(function.clone()),
                        deployment_code_hash: None,
                        checks: Some(checks),
                        verify: d.verify.clone(),
                    });
                }
            }
        }
        if !unmatched.is_empty() {
            return Err(format!(
                "verify does not check {}: declare them on a contract without verify, or remove them",
                unmatched.join(", ")
            ));
        }
        guards.validate(catalogue).map_err(|e| format!("{e:#}"))?;
        Ok(guards)
    }

    /// The contract at `address` on `chain`, with its label.
    pub fn at(&self, chain: &str, address: &str) -> Option<(&str, &Deployment)> {
        self.contracts
            .iter()
            .find(|(_, d)| d.is_at(chain, address))
            .map(|(label, d)| (label.as_str(), d))
    }

    /// The block printed once when package `package` (its id) loads: each
    /// label on the agent's `chains`, with its writes, reads and approvals.
    /// Empty when it has none there. No addresses: the lookup tools give
    /// them (D5).
    pub fn guidance(&self, package: &str, chains: &[Chain]) -> String {
        let served = |name: &str| {
            chains.iter().any(|chain| match chain {
                Chain::Evm(id) => chain_id(name) == *id,
                Chain::Svm(id) => cluster(name) == Some(id),
            })
        };
        let mut text = String::new();
        for (label, d) in &self.contracts {
            let on: Vec<_> = (d.address.keys().map(String::as_str))
                .filter(|chain| served(chain))
                .collect();
            if on.is_empty() {
                continue;
            }
            text += &format!("- `{label}` on {}\n", on.join(", "));
            for write in &d.writes {
                text += &format!("  - {}\n", d.write_line(write));
            }
            let reads: Vec<_> = (0..d.reads.len()).map(|i| d.read_line(i)).collect();
            if !reads.is_empty() {
                text += &format!("  - reads: {}\n", reads.join(", "));
            }
            let approvals: Vec<_> = (d.approval_spender.each().into_iter())
                .map(|(standard, token)| match (standard, token) {
                    (_, None) => "any ERC-20 Aomi knows".to_owned(),
                    (TokenStandard::Erc20, Some(token)) => token.to_owned(),
                    (TokenStandard::Erc721, Some(token)) => format!("{token} (ERC-721)"),
                    (TokenStandard::Erc1155, Some(token)) => format!("{token} (ERC-1155)"),
                })
                .collect();
            if !approvals.is_empty() {
                text += &format!("  - may be approved for: {}\n", approvals.join(", "));
            }
        }
        match text.is_empty() {
            true => text,
            false => format!(
                "## Contracts\nWhere an address goes, write a label (`{package}.<label>` when another package has it too) or `wallet`; the tools put in the address on the call's chain, and evm_get_contract or svm_get_program shows it. `name = x` must be x. A name listed with types in it is overloaded: write it as listed up to the colon.\n{text}"
            ),
        }
    }

    /// The review of a call to contract `label` of package `package` (its
    /// name) on `chain`, from the decoded call: its title (`Supply 1.5
    /// USDC`; the package and the function, `Aave supply`, without one) and,
    /// on the next line, the call with its named arguments, addresses as
    /// their labels or `wallet`, and any native value. `None` for a call
    /// that is none of its writes.
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep the public descriptor review API compatible with package hosts"
    )]
    pub fn review(
        &self,
        package: &str,
        label: &str,
        chain: &str,
        data: &[u8],
        value: &str,
        wallet: &str,
        lookup: &dyn Lookup,
    ) -> Option<String> {
        let d = self.contracts.get(label)?;
        let i = d.write_at(data)?;
        let write = &d.writes[i];
        let values = decode(&write.signature, &data[4..])?;
        let args: Vec<_> = values
            .iter()
            .enumerate()
            .map(|(i, v)| format!("{}: {}", arg(&write.args, i), self.shown(chain, v, wallet)))
            .collect();
        let called = name(&write.signature);
        let mut details = vec![format!("{label}.{called}({})", args.join(", "))];
        if values.iter().any(integer) {
            details.push("integers in base units".into());
        }
        let value: U256 = value.parse().unwrap_or_default();
        if !value.is_zero() {
            let amount = format_ether(value);
            let amount = amount.trim_end_matches('0').trim_end_matches('.');
            details.push(format!("sends {amount} native"));
        }
        let heading = (d.show_write(chain, i, &values, lookup, false))
            .and_then(|display| display.title)
            .unwrap_or_else(|| title(package, called));
        Some(format!("{heading}\n{}", details.join("; ")))
    }

    /// The review of a Solana instruction to program `label` of package
    /// `package`: the title, and its arguments decoded from the IDL with the
    /// accounts its checks name, or their raw bytes with a note that they
    /// did not decode. `None` for any other instruction.
    pub fn review_ix(
        &self,
        package: &str,
        label: &str,
        accounts: &[String],
        data: &[u8],
        wallet: &str,
        lookup: &dyn Lookup,
    ) -> Option<String> {
        let d = self.contracts.get(label)?;
        let (i, decoded) = d.instruction(data)?;
        let write = &d.writes[i];
        let args: Vec<_> = decoded
            .iter()
            .flat_map(Value::as_object)
            .flatten()
            .collect();
        let integers = args.iter().any(|(_, v)| v.is_number());
        let mut shown: Vec<_> = args
            .iter()
            .map(|(name, v)| match v {
                Value::String(s) => format!("{name}: {s}"),
                v => format!("{name}: {v}"),
            })
            .collect();
        for c in &write.checks {
            if let Position::Account(i) = c.at
                && let Some(key) = accounts.get(i)
            {
                let key = match self.at("solana", key) {
                    _ if key == wallet => "wallet",
                    Some((label, _)) => label,
                    None => key,
                };
                shown.push(format!("{}: {key}", c.name));
            }
        }
        let mut details = format!("{label}.{}({})", write.name, shown.join(", "));
        if decoded.is_none() {
            // Never drop what did not decode: show its bytes.
            let at = (write.selector.len() - 2) / 2;
            let raw = hex::encode(data.get(at..).unwrap_or_default());
            details += &format!("; arguments not decoded, raw 0x{raw}");
        } else if integers {
            details += "; integers in base units";
        }
        let heading = (d.show_ix(i, accounts, decoded.as_ref(), lookup, false))
            .and_then(|shown| shown.title)
            .unwrap_or_else(|| title(package, &write.name));
        Some(format!("{heading}\n{details}"))
    }

    /// Writes without a title, and reads (Solana: account types) that
    /// `skills` names as a whole word without one, each as
    /// `[onchain.<label>] <name>`: what `aomi build` lists so a package
    /// shows no call untitled.
    pub fn untitled(&self, skills: &str) -> Vec<String> {
        let named = |name: &str| {
            skills.match_indices(name).any(|(at, _)| {
                let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                !word(skills[..at].chars().next_back())
                    && !word(skills[at + name.len()..].chars().next())
            })
        };
        let mut untitled = Vec::new();
        for (label, d) in &self.contracts {
            for write in d.writes.iter().filter(|w| w.title.is_none()) {
                untitled.push(format!("[onchain.{label}] write {}", write.name));
            }
            let reads = (d.reads.iter().map(String::as_str))
                .chain(d.accounts.iter().filter_map(|a| a["name"].as_str()));
            for read in reads {
                if !d.read_titles.contains_key(read) && named(name(read)) {
                    untitled.push(format!("[onchain.{label}] read {}", name(read)));
                }
            }
        }
        untitled
    }

    /// One decoded value: an address as its label, `wallet` or itself, a
    /// uint type's largest value as `max`, and bytes longer than a word by
    /// their length.
    fn shown(&self, chain: &str, value: &DynSolValue, wallet: &str) -> String {
        let all = |values: &[DynSolValue]| {
            let each: Vec<_> = values
                .iter()
                .map(|v| self.shown(chain, v, wallet))
                .collect();
            each.join(", ")
        };
        match value {
            DynSolValue::Address(a) => {
                let a = format!("0x{}", hex::encode(a));
                match self.at(chain, &a) {
                    _ if a.eq_ignore_ascii_case(wallet) => "wallet".into(),
                    Some((label, _)) => label.into(),
                    None => a,
                }
            }
            // As the stage tool takes it.
            DynSolValue::Uint(n, bits) if *n == U256::MAX >> (256 - bits) => "max".into(),
            DynSolValue::Uint(n, _) => n.to_string(),
            DynSolValue::Int(n, _) => n.to_string(),
            DynSolValue::Bool(b) => b.to_string(),
            DynSolValue::String(s) => format!("{s:?}"),
            DynSolValue::Bytes(b) if b.len() > 32 => format!("<{} bytes>", b.len()),
            DynSolValue::Bytes(b) => format!("0x{}", hex::encode(b)),
            DynSolValue::FixedBytes(word, size) => format!("0x{}", hex::encode(&word[..*size])),
            DynSolValue::Array(v) | DynSolValue::FixedArray(v) => format!("[{}]", all(v)),
            DynSolValue::Tuple(v) | DynSolValue::CustomStruct { tuple: v, .. } => {
                format!("({})", all(v))
            }
            DynSolValue::Function(f) => format!("0x{}", hex::encode(f)),
        }
    }
}

impl Deployment {
    /// Whether it is deployed at `address` on `chain`: an EVM address in any
    /// case, a Solana key exactly.
    pub fn is_at(&self, chain: &str, address: &str) -> bool {
        self.address.get(chain).is_some_and(|a| match self.family {
            Family::Evm => a.eq_ignore_ascii_case(address),
            Family::Svm => a == address,
        })
    }

    /// The write `data` calls (the longest declared discriminator it starts
    /// with) and its arguments decoded from the IDL, `None` when they do not
    /// decode.
    fn instruction(&self, data: &[u8]) -> Option<(usize, Option<Value>)> {
        let (i, body) = (self.writes.iter().enumerate())
            .filter_map(|(i, w)| {
                Some((
                    i,
                    data.strip_prefix(hex::decode(&w.selector[2..]).ok()?.as_slice())?,
                ))
            })
            .min_by_key(|(_, body)| body.len())?;
        let write = &self.writes[i];
        // The walker decodes an account's fields; the args are one.
        let idl = Idl::from_value(serde_json::json!({
            "name": "args", "version": "0",
            "accounts": [{ "name": "args", "type": { "kind": "struct", "fields": write.args } }],
            "types": self.types,
        }));
        let decoded = idl
            .ok()
            .and_then(|idl| aomi_idl::decode_account_fields(&idl, "args", body).ok());
        Some((i, decoded))
    }

    /// The fields every view reads besides its own entry's.
    fn basis(&self) -> Basis {
        Basis {
            family: self.family,
            types: self.types.clone(),
            amounts: self.amounts.clone(),
            listed: self.listed(),
        }
    }

    /// What the display reads of it, resolved once ([`Resolved`]); `None`
    /// when a deployment-wide field changed since, so each view resolves
    /// afresh.
    fn shown(&self) -> Option<&Shown> {
        let shown = self.resolved.0.get_or_init(|| Shown {
            basis: self.basis(),
            writes: (self.writes.iter())
                .map(|w| Entry {
                    source: w.clone(),
                    view: self.fresh_write(w),
                })
                .collect(),
            reads: (0..self.reads.len())
                .map(|i| {
                    let (read, args, outputs, title) = self.read_source(i);
                    Entry {
                        view: Ok(self.fresh_read(args, outputs, title)),
                        source: (
                            read.clone(),
                            args.to_vec(),
                            outputs.to_vec(),
                            title.cloned(),
                        ),
                    }
                })
                .collect(),
            accounts: (self.accounts.iter())
                .map(|account| {
                    let title = self.account_title(account);
                    Entry {
                        view: self.fresh_account(account, title),
                        source: (account.clone(), title.cloned()),
                    }
                })
                .collect(),
        });
        let current = shown.basis.family == self.family
            && shown.basis.listed == self.listed()
            && shown.basis.amounts == self.amounts
            && shown.basis.types == self.types;
        current.then_some(shown)
    }

    /// The writes a check holds to resolving: with `all` every one, else
    /// (reopening a stored 1.0 release, which never checked) the titled
    /// ones.
    fn checked(&self, all: bool) -> impl Iterator<Item = &Write> {
        (self.writes.iter()).filter(move |w| all || w.title.is_some())
    }

    /// The account types a check holds to resolving: with `all` every one,
    /// else none (1.0 has no account titles).
    fn checked_accounts(&self, all: bool) -> impl Iterator<Item = &Value> {
        self.accounts.iter().filter(move |_| all)
    }

    /// Every reference a checked instruction's or account type's value can
    /// reach resolves, titled or not, as the decoder and display read it.
    fn check_types(&self, all: bool) -> Result<(), String> {
        if self.family != Family::Svm {
            return Ok(());
        }
        for write in self.checked(all) {
            for arg in &write.args {
                aomi_idl::check_type(&self.types, &arg["type"])
                    .map_err(|e| format!("write {}: {}: {e}", write.name, arg["name"]))?;
            }
        }
        for account in self.checked_accounts(all) {
            aomi_idl::check_type(&self.types, &account["type"])
                .map_err(|e| format!("account {}: {e}", account["name"]))?;
        }
        Ok(())
    }

    /// Every checked write and account type resolves to a view.
    fn check_resolves(&self, all: bool) -> Result<(), String> {
        for write in self.checked(all) {
            self.write_view(write)?;
        }
        for account in self.checked_accounts(all) {
            self.account_view(account)?;
        }
        Ok(())
    }

    /// The view of `write`: resolved once when it reads as it did then.
    fn write_view(&self, write: &Write) -> Result<Cow<'_, View>, String> {
        let entry = self.shown().and_then(|shown| {
            (shown.writes.iter())
                .find(|e| e.source.selector == write.selector && e.source.name == write.name)
        });
        cached(entry, |source| source == write, || self.fresh_write(write))
    }

    /// The view of read `i`, by its signature.
    fn read_view(&self, i: usize) -> Cow<'_, View> {
        let (read, args, outputs, title) = self.read_source(i);
        let entry =
            (self.shown()).and_then(|shown| shown.reads.iter().find(|e| e.source.0 == *read));
        let current = |(_, a, o, t): &ReadSource| a == args && o == outputs && t.as_ref() == title;
        let fresh = || self.fresh_read(args, outputs, title);
        cached(entry, current, || Ok(fresh())).unwrap_or_else(|_| Cow::Owned(fresh()))
    }

    /// The view of `account`, an entry of `accounts`, by its name.
    fn account_view(&self, account: &Value) -> Result<Cow<'_, View>, String> {
        let title = self.account_title(account);
        let entry = self.shown().and_then(|shown| {
            (shown.accounts.iter()).find(|e| e.source.0["name"] == account["name"])
        });
        let current = |(a, t): &(Value, Option<String>)| a == account && t.as_ref() == title;
        cached(entry, current, || self.fresh_account(account, title))
    }

    fn fresh_write(&self, write: &Write) -> Result<View, String> {
        let fields = self
            .write_fields(write)
            .map_err(|e| format!("write {}: {e}", write.name))?;
        Ok(View::new(fields, write.title.as_ref()))
    }

    /// Read `i` as its view reads it: signature, arguments, outputs, title.
    fn read_source(&self, i: usize) -> (&String, &[Value], &[Value], Option<&String>) {
        let read = &self.reads[i];
        let args = self.read_args.get(i).map(Vec::as_slice).unwrap_or_default();
        let outputs = (self.read_outputs.get(i))
            .map(Vec::as_slice)
            .unwrap_or_default();
        (read, args, outputs, self.read_titles.get(read))
    }

    fn fresh_read(&self, args: &[Value], outputs: &[Value], title: Option<&String>) -> View {
        let mut fields = evm_fields(args, Some(outputs));
        self.bind(&mut fields);
        View::new(fields, title)
    }

    /// The read title of `account`, an entry of `accounts`.
    fn account_title(&self, account: &Value) -> Option<&String> {
        (account["name"].as_str()).and_then(|n| self.read_titles.get(n))
    }

    fn fresh_account(&self, account: &Value, title: Option<&String>) -> Result<View, String> {
        Ok(View::new(self.account_fields(account)?, title))
    }

    /// The values of write `write` (Solana: with the instruction's
    /// accounts), its amounts bound.
    fn write_fields(&self, write: &Write) -> Result<Fields, String> {
        let mut fields = match self.family {
            Family::Evm => evm_fields(&write.args, None),
            Family::Svm => svm_fields(&write.args, &write.accounts, &self.types)?,
        };
        self.bind(&mut fields);
        Ok(fields)
    }

    /// The values of `account`, an entry of `accounts`, as `result.*`.
    fn account_fields(&self, account: &Value) -> Result<Fields, String> {
        let mut fields = Fields {
            outputs: true,
            ..Fields::default()
        };
        let members = account["type"]["fields"].as_array().map(Vec::as_slice);
        let members = members.unwrap_or_default();
        fields.roots = (members.iter())
            .filter_map(|m| m["name"].as_str().map(str::to_owned))
            .collect();
        svm_members(
            members,
            (&Key::root(true), None),
            &self.types,
            &mut fields,
            0,
        )?;
        self.bind(&mut fields);
        Ok(fields)
    }

    /// How many tokens `tokens` lists (as many on each chain).
    fn listed(&self) -> usize {
        self.tokens.values().next().map_or(0, Vec::len)
    }

    fn bind(&self, fields: &mut Fields) {
        fields.listed = self.listed();
        for (key, target) in &self.amounts {
            fields.bind(key, target);
        }
    }

    /// The write `calldata` calls, by its selector: its position.
    fn write_at(&self, calldata: &[u8]) -> Option<usize> {
        let selector = format!("0x{}", hex::encode(calldata.get(..4)?));
        self.writes.iter().position(|w| w.selector == selector)
    }

    /// The display of a call on `chain` with these values: `title`
    /// rendered, the chips of every typed value but the call's own
    /// `excluded` addresses (only the title without `chips`).
    #[expect(
        clippy::too_many_arguments,
        reason = "One rendering for writes, reads, instructions and accounts"
    )]
    fn show(
        &self,
        chain: &str,
        view: &View,
        inputs: &Value,
        outputs: Option<&Value>,
        excluded: &[&str],
        lookup: &dyn Lookup,
        chips: bool,
    ) -> Display {
        let listed = self
            .tokens
            .get(chain)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let call = Call::new(
            &view.fields,
            inputs,
            outputs,
            chain,
            excluded,
            listed,
            lookup,
        );
        match chips {
            true => call.display(view.title.as_ref()),
            false => Display {
                title: call.title(view.title.as_ref()),
                chips: Vec::new(),
            },
        }
    }

    /// The display of write `i` called on `chain` with decoded `values`;
    /// `None` when it has no address there.
    fn show_write(
        &self,
        chain: &str,
        i: usize,
        values: &[DynSolValue],
        lookup: &dyn Lookup,
        chips: bool,
    ) -> Option<Display> {
        let called = self.address.get(chain)?;
        let write = &self.writes[i];
        let view = self.write_view(write).ok()?;
        let inputs = named(values, &write.args);
        Some(self.show(chain, &view, &inputs, None, &[called], lookup, chips))
    }

    /// The display of an EVM call to it on `chain`: the write or read
    /// `calldata` selects, decoded; a read's return data `output` fills
    /// `result.*`. The title is its `title` when that renders; the chips
    /// come from every typed value but the contract itself. `None` for a
    /// call that is none of its writes and reads, or a chain it has no
    /// address on.
    pub fn display_call(
        &self,
        chain: &str,
        calldata: &[u8],
        output: Option<&[u8]>,
        lookup: &dyn Lookup,
    ) -> Option<Display> {
        if let Some(i) = self.write_at(calldata) {
            let values = decode(&self.writes[i].signature, &calldata[4..])?;
            return self.show_write(chain, i, &values, lookup, true);
        }
        let called = self.address.get(chain)?;
        let selector = calldata.get(..4)?;
        let i = (self.reads.iter())
            .position(|r| Function::parse(r).is_ok_and(|f| f.selector() == selector))?;
        let read = &self.reads[i];
        let values = decode(read, &calldata[4..])?;
        let inputs = named(
            &values,
            self.read_args.get(i).map(Vec::as_slice).unwrap_or_default(),
        );
        let params = self
            .read_outputs
            .get(i)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let outputs = output.and_then(|o| Some(named(&decode_params(params, o)?, params)));
        Some(self.show(
            chain,
            &self.read_view(i),
            &inputs,
            outputs.as_ref(),
            &[called],
            lookup,
            true,
        ))
    }

    /// The display of Solana instruction `i` with `accounts` and its
    /// arguments `decoded`, by the IDL's names; `None` for an EVM contract.
    fn show_ix(
        &self,
        i: usize,
        accounts: &[String],
        decoded: Option<&Value>,
        lookup: &dyn Lookup,
        chips: bool,
    ) -> Option<Display> {
        let mut inputs = serde_json::Map::new();
        for (name, key) in self.writes[i].accounts.iter().zip(accounts) {
            inputs.insert(name.clone(), Value::String(key.clone()));
        }
        for (name, value) in decoded.and_then(Value::as_object).into_iter().flatten() {
            inputs.insert(name.clone(), value.clone());
        }
        let (chain, program) = self.program()?;
        let view = self.write_view(&self.writes[i]).ok()?;
        let inputs = Value::Object(inputs);
        Some(self.show(chain, &view, &inputs, None, &[program], lookup, chips))
    }

    /// A Solana program's chain and address, as it is deployed: never a
    /// chain in their place, and `None` for an EVM contract.
    fn program(&self) -> Option<(&str, &str)> {
        let (chain, address) = self.address.iter().next()?;
        (self.family == Family::Svm).then_some((chain, address))
    }

    /// The display of a Solana instruction to this program: the write
    /// `data` calls, its arguments and `accounts` by the IDL's names;
    /// `None` for an EVM contract.
    pub fn display_ix(
        &self,
        accounts: &[String],
        data: &[u8],
        lookup: &dyn Lookup,
    ) -> Option<Display> {
        let (i, decoded) = self.instruction(data)?;
        self.show_ix(i, accounts, decoded.as_ref(), lookup, true)
    }

    /// The display of the Solana account at `address`, of type `account`
    /// this program owns, its data decoded to `fields` (the host's IDL
    /// decoding): its read title over `result.*` and the chips of its typed
    /// fields, never the account itself or this program. `None` for an
    /// account type the IDL does not have, and an EVM contract.
    pub fn display_account(
        &self,
        account: &str,
        address: &str,
        fields: &Value,
        lookup: &dyn Lookup,
    ) -> Option<Display> {
        let (chain, program) = self.program()?;
        let found = (self.accounts.iter()).find(|a| a["name"] == account)?;
        let view = self.account_view(found).ok()?;
        Some(self.show(
            chain,
            &view,
            &Value::Null,
            Some(fields),
            &[address, program],
            lookup,
            true,
        ))
    }

    /// The canonical signature of the write or read `name` names: a function
    /// name, or a full signature.
    pub fn function(&self, name: &str) -> Result<&str, String> {
        if self.interface.is_none() {
            return Err(format!(
                "{name}: it has only an address; write the full signature"
            ));
        }
        let signatures = self.writes.iter().map(|w| w.signature.as_str());
        let matching: Vec<_> = signatures
            .chain(self.reads.iter().map(String::as_str))
            .filter(|s| *s == name || self::name(s) == name)
            .collect();
        match matching.as_slice() {
            [signature] => Ok(signature),
            [] => Err(format!("{name} is not one of its writes or reads")),
            overloads => Err(format!(
                "{name} is overloaded; write one of {}",
                overloads.join(", ")
            )),
        }
    }

    /// A write as the guidance shows it: its arguments as declared, each
    /// checked one with what it must be, then a Solana instruction's checked
    /// accounts.
    fn write_line(&self, write: &Write) -> String {
        let mut args: Vec<_> = write.args.iter().map(declared).collect();
        let mut fields = Vec::new();
        let mut accounts = Vec::new();
        for check in &write.checks {
            let operator = if check.action.is_block() {
                "="
            } else {
                "should be"
            };
            let constraint = format!(" {operator} {}", check.expect.words());
            match check.at {
                Position::Arg(i) if check.path.is_empty() => {
                    if let Some(arg) = args.get_mut(i) {
                        arg.push_str(&constraint);
                    }
                }
                Position::Arg(_) => fields.push(format!("{}{constraint}", check.name)),
                Position::Account(_) => accounts.push(format!("{}{constraint}", check.name)),
            }
        }
        let mut line = self.call_line(&write.signature, &args);
        if !fields.is_empty() {
            line += &format!(" with {}", fields.join(", "));
        }
        if !accounts.is_empty() {
            line += &format!(" with accounts {}", accounts.join(", "));
        }
        if write.native_value {
            line += ", may send native value";
        }
        line
    }

    /// Read `i` with its arguments, or its signature when its row has none.
    fn read_line(&self, i: usize) -> String {
        match self.read_args.get(i) {
            Some(args) => {
                let args: Vec<_> = args.iter().map(declared).collect();
                self.call_line(&self.reads[i], &args)
            }
            None => self.reads[i].clone(),
        }
    }

    /// `name(args)`; an overloaded EVM function by its signature, then them.
    fn call_line(&self, signature: &str, args: &[String]) -> String {
        match (self.family, self.function(name(signature))) {
            (Family::Evm, Err(_)) => format!("{signature}: {}", args.join(", ")),
            _ => format!("{}({})", name(signature), args.join(", ")),
        }
    }

    fn compile(
        label: &str,
        contract: &Contract,
        onchain: &BTreeMap<String, Contract>,
        chains: &[String],
        members: &BTreeMap<String, Vec<u8>>,
        grammar: Grammar,
    ) -> Result<Self, String> {
        let family = contract
            .family()
            .ok_or("address names no known chain; use chain names such as ethereum or solana")?;
        let mut address = BTreeMap::new();
        for (chain, value) in &contract.address {
            if !CHAINS
                .iter()
                .any(|(name, f, _)| name == chain && *f == family)
            {
                return Err(format!(
                    "address chain {chain} is not a known {} chain",
                    word(family)
                ));
            }
            if !chains
                .iter()
                .any(|declared| declared == chain || wildcard_family(declared) == Some(family))
            {
                return Err(format!("address chain {chain} is not in [package] chains"));
            }
            address.insert(chain.clone(), checked_address(family, value)?);
        }
        let verify = match &contract.verify {
            None => None,
            Some(verify) => {
                let id = verify
                    .strip_prefix("builtin/")
                    .filter(|id| id.starts_with(&format!("{}/", word(family))))
                    .ok_or_else(|| {
                        format!("verify {verify:?} is not builtin/{}/<id>", word(family))
                    })?;
                if !crate::guards::is_evaluator(id).map_err(|e| e.to_string())? {
                    return Err(format!("verify {verify:?} names no builtin evaluator"));
                }
                Some(id.to_owned())
            }
        };
        for (_, token) in contract.approval_spender.each() {
            let Some(token) = token else { continue };
            let entry = onchain
                .get(token)
                .ok_or_else(|| format!("approval_spender {token} is not an [onchain] label"))?;
            if !entry.address.keys().any(|c| address.contains_key(c)) {
                return Err(format!("approval_spender {token} shares no chain with it"));
            }
        }
        let path = interface(family, label);
        let interface = match members.get(&path) {
            Some(bytes) => {
                Some(Interface::parse(family, bytes).map_err(|e| format!("{path}: {e}"))?)
            }
            None if contract.address_only() => None,
            None => return Err(format!("{path} is not in the bundle")),
        };
        for (i, name) in contract.write.iter().enumerate() {
            if contract.write[..i].contains(name) {
                return Err(format!("write {name} is listed twice"));
            }
        }
        let unwritten = |key: &str, name: &String| {
            (!contract.write.contains(name)).then(|| format!("{key} {name} is not in write"))
        };
        if let Some(e) = contract
            .native_value
            .iter()
            .find_map(|n| unwritten("native_value", n))
        {
            return Err(e);
        }
        if let Some(e) = (contract.check.keys())
            .map(|n| ("check", n))
            .chain(contract.warn.keys().map(|n| ("warn", n)))
            .find_map(|(key, n)| unwritten(key, n))
        {
            return Err(e);
        }
        let mut writes = Vec::new();
        for name in &contract.write {
            let found = (interface.as_ref())
                .ok_or_else(|| format!("{path} is not in the bundle"))?
                .find(name)?;
            let native_value = contract.native_value.contains(name);
            if native_value && !found.payable {
                return Err(format!("native_value {name} is not payable"));
            }
            let mut checks = Vec::new();
            let written = [
                ("check", TableAction::Block, &contract.check),
                ("warn", TableAction::Warn, &contract.warn),
            ];
            for (key, action, table) in written {
                for (arg, expect) in table.get(name).into_iter().flatten() {
                    let slot = found.slot(arg).ok_or_else(|| {
                        format!("{key} {name}: {arg} is not one of its arguments")
                    })?;
                    slot.accepts(expect, &contract.address, onchain)
                        .map_err(|e| format!("{key} {name}.{arg}: {e}"))?;
                    if checks
                        .iter()
                        .any(|c: &Check| c.at == slot.at && c.path == slot.path)
                    {
                        return Err(format!("{key} {name}: {arg} is checked twice"));
                    }
                    checks.push(Check {
                        name: arg.clone(),
                        at: slot.at,
                        path: slot.path,
                        expect: expect.clone(),
                        action,
                    });
                }
            }
            let accounts = (found.slots.iter())
                .filter(|s| matches!(s.kind, Kind::Account))
                .map(|s| s.name.clone());
            writes.push(Write {
                name: name.clone(),
                args: found.args,
                signature: found.signature,
                selector: found.selector,
                native_value,
                checks,
                title: contract.title.get(name).cloned(),
                accounts: accounts.collect(),
            });
        }
        let reads = interface.as_ref().map(Interface::reads).unwrap_or_default();
        let mut deployment = Self {
            family,
            address,
            approval_spender: contract.approval_spender.clone(),
            verify,
            reads: reads.iter().map(|f| f.signature()).collect(),
            read_args: reads.iter().map(|f| args(&f.inputs)).collect(),
            read_outputs: reads.iter().map(|f| args(&f.outputs)).collect(),
            writes,
            types: match &interface {
                Some(Interface::Idl(idl)) => idl.types.clone(),
                _ => Vec::new(),
            },
            accounts: match &interface {
                Some(Interface::Idl(idl)) => account_types(idl)?,
                _ => Vec::new(),
            },
            interface: interface.as_ref().map(|_| path.clone()),
            name: contract.name.clone(),
            icon: contract.icon.clone(),
            token: None,
            account: contract.account,
            amounts: contract.amounts.clone(),
            tokens: BTreeMap::new(),
            read_titles: BTreeMap::new(),
            resolved: Resolved::default(),
        };
        for chain in contract.address.keys() {
            let mut list = Vec::new();
            for token in &contract.tokens {
                let at =
                    (onchain.get(token).and_then(|t| t.address.get(chain))).ok_or_else(|| {
                        format!("tokens: {token} is no [onchain] label with an address on {chain}")
                    })?;
                list.push(checked_address(family, at)?);
            }
            if !list.is_empty() {
                deployment.tokens.insert(chain.clone(), list);
            }
        }
        deployment.token = (contract.token.as_ref())
            .map(|token| deployment.compile_token(label, token, onchain))
            .transpose()?;
        if let Some(name) = &contract.name
            && !plain_name(name, 32)
        {
            return Err(
                "name: 1 to 32 characters on one line, without braces, surrounding spaces or invisible characters".into(),
            );
        }
        if contract.account {
            let plain = family == Family::Svm
                && contract.address_only()
                && interface.is_none()
                && contract.token.is_none()
                && contract.title.is_empty()
                && contract.amounts.is_empty()
                && contract.tokens.is_empty()
                && contract.approval_spender == Approvals::default();
            if !plain {
                return Err(format!(
                    "account = true is a plain Solana account: an address, a name and an icon, no {path}, token, title or amounts"
                ));
            }
        }
        // Every listed instruction and account type resolves. 1.0 never
        // checked: reopening a stored 1.0 release holds only its titled
        // writes to it, so it keeps opening past an instruction it never
        // shows. A new release holds every one ([`Descriptor::check_new`]).
        let all = grammar == Grammar::V1_1;
        deployment.check_types(all)?;
        if !contract.title.is_empty() || !contract.amounts.is_empty() {
            deployment.compile_titles(&contract.title, &path, grammar)?;
        }
        deployment.check_resolves(all)?;
        Ok(deployment)
    }

    /// Checks `token` and returns it as the descriptor keeps it: own token
    /// decimals per chain.
    fn compile_token(
        &self,
        label: &str,
        token: &TokenEntry,
        onchain: &BTreeMap<String, Contract>,
    ) -> Result<TokenEntry, String> {
        let own = match token {
            TokenEntry::Registry(id) if id == TOKEN_REGISTRY => return Ok(token.clone()),
            TokenEntry::Registry(id) => {
                return Err(format!(
                    "token {id:?}: a reference is \"{TOKEN_REGISTRY}\"; a token of this package is {{ symbol, name, decimals }}"
                ));
            }
            TokenEntry::Own(own) => own,
        };
        let symbol = &own.symbol;
        if !(1..=16).contains(&symbol.len())
            || !symbol
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+$-".contains(&b))
        {
            return Err(format!(
                "token symbol {symbol:?}: 1 to 16 ASCII letters, digits or . _ + $ -"
            ));
        }
        let name = &own.name;
        if !plain_name(name, 40) {
            return Err(format!(
                "token name {name:?}: 1 to 40 characters on one line, without braces, surrounding spaces or invisible characters"
            ));
        }
        let decimals = match &own.decimals {
            Decimals::All(n) => self.address.keys().map(|c| (c.clone(), *n)).collect(),
            Decimals::PerChain(each) => {
                let chains: Vec<_> = each.keys().collect();
                if !chains.iter().copied().eq(self.address.keys()) {
                    return Err(format!(
                        "token decimals: one per chain of address ({}), or one number",
                        self.address.keys().cloned().collect::<Vec<_>>().join(", ")
                    ));
                }
                each.clone()
            }
        };
        if let Some((chain, n)) = decimals.iter().find(|(_, n)| **n > 36) {
            return Err(format!("token decimals {n} on {chain}: at most 36"));
        }
        if let Some(underlying) = &own.underlying {
            let entry = (onchain.get(underlying))
                .filter(|entry| underlying != label && entry.token.is_some())
                .ok_or_else(|| {
                    format!("token underlying {underlying} is not another token entry")
                })?;
            if !entry.address.keys().any(|c| self.address.contains_key(c)) {
                return Err(format!(
                    "token underlying {underlying} shares no chain with it"
                ));
            }
        }
        Ok(TokenEntry::Own(OwnToken {
            decimals: Decimals::PerChain(decimals),
            ..own.clone()
        }))
    }

    /// Sorts `title` into write and read titles, checks each against the
    /// values it names under `grammar`, and checks that each `amounts`
    /// binding applies to some write or read. 1.0 titled writes only.
    fn compile_titles(
        &mut self,
        titles: &BTreeMap<String, String>,
        path: &str,
        grammar: Grammar,
    ) -> Result<(), String> {
        if self.interface.is_none() {
            let key = titles.keys().next().map_or("amounts", |_| "title");
            return Err(format!("{key} needs {path}: it has only an address"));
        }
        for (name, title) in titles {
            if self.writes.iter().any(|w| w.name == *name) {
                continue;
            }
            if grammar == Grammar::V1_0 {
                return Err(format!("title {name} is not in write"));
            }
            let read = self.read_named(name)?.to_owned();
            if self.read_titles.insert(read, title.clone()).is_some() {
                return Err(format!("title {name}: another title names the same read"));
            }
        }
        // The titles are all sorted: resolve what the display reads, once.
        let mut unbound: Vec<(&String, &String)> = self.amounts.iter().collect();
        let mut check = |name: &str, view: &View, title: Option<&String>| {
            if let Some(title) = title {
                Template::compile(title, &view.fields, grammar)
                    .map_err(|e| format!("title {name}: {e}"))?;
            }
            // Only a binding makes an on-chain value an amount.
            unbound.retain(|(key, _)| {
                !matches!(
                    view.fields.slot(key).and_then(|s| s.role.as_ref()),
                    Some(Role::Amount { .. })
                )
            });
            Ok::<_, String>(())
        };
        let all = grammar == Grammar::V1_1;
        for write in self.checked(all) {
            let view = self.write_view(write)?;
            check(&write.name, &view, write.title.as_ref())?;
        }
        for (i, read) in self.reads.iter().enumerate() {
            check(name(read), &self.read_view(i), self.read_titles.get(read))?;
        }
        for account in self.checked_accounts(all) {
            let view = self.account_view(account)?;
            let account = account["name"].as_str().unwrap_or_default();
            check(account, &view, self.read_titles.get(account))?;
        }
        match unbound.first() {
            Some((key, target)) => Err(format!(
                "amounts {key} = {target:?}: no write or read has an integer {key} and an address {target} (or write \"{NATIVE}\")"
            )),
            None => Ok(()),
        }
    }

    /// The read (EVM: view function, by name or full signature; Solana:
    /// account type) a read title names.
    /// A listed write of the same name makes a bare name overloaded too.
    fn read_named(&self, name: &str) -> Result<&str, String> {
        let matching: Vec<&str> = match self.family {
            Family::Evm => (self.writes.iter().map(|w| w.signature.as_str()))
                .chain(self.reads.iter().map(String::as_str))
                .filter(|r| *r == name || self::name(r) == name)
                .collect(),
            Family::Svm => (self.accounts.iter())
                .filter_map(|a| a["name"].as_str())
                .filter(|a| *a == name)
                .collect(),
        };
        match (matching.as_slice(), self.family) {
            ([read], Family::Svm) => Ok(read),
            ([read], Family::Evm) if self.reads.iter().any(|r| r == read) => Ok(read),
            ([] | [_], Family::Evm) => Err(format!(
                "title {name} is not one of its writes or view functions"
            )),
            ([], Family::Svm) => Err(format!(
                "title {name} is not one of its writes or account types"
            )),
            (overloads, _) => Err(format!(
                "title {name} is overloaded; write one of {}",
                overloads.join(", ")
            )),
        }
    }
}

/// An IDL's account types, `{ name, type }`, each type as the decoder
/// resolves it; an error for one that does not resolve.
fn account_types(idl: &Idl) -> Result<Vec<Value>, String> {
    (idl.accounts.iter())
        .map(|account| {
            let ty = aomi_idl::account_type(idl, &account.name)
                .map_err(|e| format!("account {}: {e}", account.name))?;
            Ok(serde_json::json!({ "name": account.name, "type": ty }))
        })
        .collect()
}

/// The names in `names` more than one value has, in one pass.
fn repeated<'a>(names: impl Iterator<Item = &'a str>) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    let mut repeated = BTreeSet::new();
    for name in names {
        if !seen.insert(name) {
            repeated.insert(name);
        }
    }
    repeated
}

/// The values of an EVM function: `inputs` by name (an unnamed one by
/// position, tuple members as `<arg>.<member>`), and with `outputs` a
/// read's as `result.*`. A name two parameters share is ambiguous.
fn evm_fields(inputs: &[Value], outputs: Option<&[Value]>) -> Fields {
    let mut fields = Fields {
        outputs: outputs.is_some(),
        ..Fields::default()
    };
    let outputs = outputs.unwrap_or_default();
    fields.roots = (0..inputs.len()).map(|i| arg(inputs, i)).collect();
    fields
        .roots
        .extend((0..outputs.len()).map(|i| arg(outputs, i)));
    evm_slots(inputs, &Key::root(false), None, &mut fields);
    evm_slots(outputs, &Key::root(true), None, &mut fields);
    fields
}

/// `params` as slots below `parent`, in an element of an array of fixed
/// length `len` when it has one.
fn evm_slots(params: &[Value], parent: &Key, len: Option<usize>, fields: &mut Fields) {
    let names: Vec<String> = (0..params.len()).map(|i| arg(params, i)).collect();
    let repeated = repeated(names.iter().map(String::as_str));
    for name in &repeated {
        fields.ambiguous(parent.join(name));
    }
    for (param, name) in params.iter().zip(&names) {
        if repeated.contains(name.as_str()) {
            continue;
        }
        let declared = param["type"].as_str().unwrap_or_default();
        // An array's elements are `<name>[]`, one array deep.
        let (key, ty, len) = match declared.strip_suffix(']').and_then(|t| t.rsplit_once('[')) {
            None => (parent.join(name), declared, len),
            Some((element, size)) if !element.ends_with(']') && !parent.in_array() => {
                (parent.join(name).each(), element, size.parse().ok())
            }
            Some(_) => continue,
        };
        if ty == "tuple" {
            let members = param["components"].as_array().map(Vec::as_slice);
            evm_slots(members.unwrap_or_default(), &key, len, fields);
            continue;
        }
        let kind = match ty {
            "address" => show::Kind::Address,
            "string" => show::Kind::Text,
            _ => match ty.strip_prefix("uint").map(|bits| bits.parse::<usize>()) {
                Some(Ok(bits)) if (8..=256).contains(&bits) => show::Kind::Uint {
                    max: U256::MAX >> (256 - bits),
                },
                Some(Err(_)) if ty == "uint" => show::Kind::Uint { max: U256::MAX },
                _ if ty.starts_with("int") => show::Kind::Int,
                _ => show::Kind::Other,
            },
        };
        let role = (kind == show::Kind::Address).then_some(Role::Address);
        fields.push(show::Slot {
            key,
            plain: declared == "address",
            declared: declared.to_owned(),
            kind,
            role,
            len,
        });
    }
}

/// The values of a Solana instruction: its args (struct members as
/// `<arg>.<member>`) and its accounts, each an address. A name two of them
/// share (an argument and an account, or two accounts of flattened groups)
/// is ambiguous. An error for a type that does not resolve.
fn svm_fields(args: &[Value], accounts: &[String], types: &[Value]) -> Result<Fields, String> {
    let mut fields = Fields::default();
    let names =
        (args.iter().filter_map(|a| a["name"].as_str())).chain(accounts.iter().map(String::as_str));
    fields.roots = names.clone().map(str::to_owned).collect();
    for name in repeated(names) {
        fields.ambiguous(Key::input(name));
    }
    svm_members(args, (&Key::root(false), None), types, &mut fields, 0)?;
    for account in accounts {
        fields.push(show::Slot {
            key: Key::input(account.clone()),
            declared: ACCOUNT.into(),
            kind: show::Kind::Address,
            role: Some(Role::Address),
            plain: false,
            len: None,
        });
    }
    Ok(fields)
}

/// IDL fields `{ name, type }` as slots below `parent`, a name two share
/// ambiguous; a struct's members below it, a few levels deep. A type
/// resolves as the decoder resolves it, through `defined` and the wrapper
/// it reads (`option`) in one bounded pass ([`aomi_idl::resolve_present`]):
/// one that does not resolve is an error. The declared type is as written
/// (`option<pubkey>`).
fn svm_members(
    members: &[Value],
    (parent, len): (&Key, Option<usize>),
    types: &[Value],
    fields: &mut Fields,
    depth: u8,
) -> Result<(), String> {
    let repeated = repeated(members.iter().filter_map(|m| m["name"].as_str()));
    for name in &repeated {
        fields.ambiguous(parent.join(name));
    }
    for field in members {
        let Some(name) = field["name"].as_str() else {
            continue;
        };
        let at = parent.join(name);
        let read = |ty| aomi_idl::resolve_present(types, ty).map_err(|e| format!("{at}: {e}"));
        let ty = read(&field["type"])?;
        if repeated.contains(name) {
            continue;
        }
        // A `vec` or `array`'s elements are `<name>[]`, one array deep.
        let (key, ty, len) = match ty.get("vec").or_else(|| ty["array"].get(0)) {
            None => (at.clone(), ty, len),
            Some(_) if parent.in_array() => continue,
            Some(element) => {
                let len = ty["array"][1]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok());
                (at.each(), read(element)?, len)
            }
        };
        if ty.get("kind").is_some() {
            if let Some(members) = ty["fields"].as_array().filter(|_| depth < 4) {
                svm_members(members, (&key, len), types, fields, depth + 1)?;
            }
            continue;
        }
        let kind = match ty.as_str().unwrap_or_default() {
            "pubkey" | "publicKey" => show::Kind::Address,
            "string" => show::Kind::Text,
            int @ ("u8" | "u16" | "u32" | "u64" | "u128") => {
                let bits: usize = int[1..].parse().unwrap_or(64);
                show::Kind::Uint {
                    max: U256::MAX >> (256 - bits),
                }
            }
            "i8" | "i16" | "i32" | "i64" | "i128" => show::Kind::Int,
            _ => show::Kind::Other,
        };
        let role = (kind == show::Kind::Address).then_some(Role::Address);
        fields.push(show::Slot {
            key,
            declared: idl_type(&field["type"]),
            kind,
            role,
            plain: matches!(field["type"].as_str(), Some("pubkey" | "publicKey")),
            len,
        });
    }
    Ok(())
}

/// The values of `data`, ABI-encoded as `signature`'s inputs.
fn decode(signature: &str, data: &[u8]) -> Option<Vec<DynSolValue>> {
    let function = Function::parse(signature).ok()?;
    let types = (function.inputs.iter())
        .map(|p| p.resolve().ok())
        .collect::<Option<Vec<_>>>()?;
    match DynSolType::Tuple(types).abi_decode_params(data).ok()? {
        DynSolValue::Tuple(values) => Some(values),
        _ => None,
    }
}

/// `data` decoded as `params`, an ABI parameter list as declared.
fn decode_params(params: &[Value], data: &[u8]) -> Option<Vec<DynSolValue>> {
    let types = (params.iter())
        .map(|p| {
            serde_json::from_value::<Param>(p.clone())
                .ok()?
                .resolve()
                .ok()
        })
        .collect::<Option<Vec<_>>>()?;
    match DynSolType::Tuple(types).abi_decode_params(data).ok()? {
        DynSolValue::Tuple(values) => Some(values),
        _ => None,
    }
}

/// Decoded values as one object by `params`' names (an unnamed one by
/// position): addresses lowercased, integers as decimal strings, tuples as
/// objects, arrays as arrays.
fn named(values: &[DynSolValue], params: &[Value]) -> Value {
    let object = values.iter().enumerate().map(|(i, v)| {
        (
            arg(params, i),
            json(v, params.get(i).unwrap_or(&Value::Null)),
        )
    });
    Value::Object(object.collect())
}

fn json(value: &DynSolValue, param: &Value) -> Value {
    let members = param["components"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    match value {
        DynSolValue::Address(a) => Value::String(format!("0x{}", hex::encode(a))),
        DynSolValue::Uint(n, _) => Value::String(n.to_string()),
        DynSolValue::Int(n, _) => Value::String(n.to_string()),
        DynSolValue::Bool(b) => Value::Bool(*b),
        DynSolValue::String(s) => Value::String(s.clone()),
        DynSolValue::Bytes(b) => Value::String(format!("0x{}", hex::encode(b))),
        DynSolValue::FixedBytes(word, size) => {
            Value::String(format!("0x{}", hex::encode(&word[..*size])))
        }
        DynSolValue::Tuple(v) | DynSolValue::CustomStruct { tuple: v, .. } => named(v, members),
        DynSolValue::Array(v) | DynSolValue::FixedArray(v) => {
            Value::Array(v.iter().map(|item| json(item, param)).collect())
        }
        DynSolValue::Function(f) => Value::String(format!("0x{}", hex::encode(f))),
    }
}

impl Expect {
    /// What the value must be, in plain words and without an address.
    fn words(&self) -> String {
        let named = |text: &str| match text.strip_prefix('$') {
            Some(label) => label.to_owned(),
            None if is_address(Family::Evm, text) || is_address(Family::Svm, text) => {
                "a fixed address".to_owned()
            }
            None => text.to_owned(),
        };
        match self {
            Self::Text(text) if text == ArgCheck::NONZERO => "nonzero".to_owned(),
            Self::Text(text) => named(text),
            Self::Any(options) => {
                let words: Vec<_> = options.iter().map(Self::words).collect();
                words.join(" or ")
            }
            Self::Integer(n) => n.to_string(),
            Self::Bool(b) => b.to_string(),
            Self::TokenOwner(owner) => {
                format!("a token account of {}", named(&owner.token_owner))
            }
        }
    }
}

/// An argument as its interface declares it, `address asset`.
fn declared(arg: &Value) -> String {
    let ty = match (arg["type"].as_str(), arg["components"].as_array()) {
        (Some(ty), Some(members)) if ty.starts_with("tuple") => {
            let members: Vec<_> = members.iter().map(declared).collect();
            format!("({}){}", members.join(", "), &ty["tuple".len()..])
        }
        _ => idl_type(&arg["type"]),
    };
    match arg["name"].as_str() {
        Some(name) if !name.is_empty() => format!("{ty} {name}"),
        _ => ty,
    }
}

/// An ABI or IDL type: `u64`, `Terms`, `option<u64>`, `[u8; 32]`.
fn idl_type(ty: &Value) -> String {
    match ty.as_object().and_then(|ty| ty.iter().next()) {
        None => ty.as_str().unwrap_or_default().to_owned(),
        Some((kind, of)) if kind == "defined" => (of.as_str().or(of["name"].as_str()))
            .unwrap_or_default()
            .to_owned(),
        Some((kind, of)) if kind == "array" => {
            format!("[{}; {}]", idl_type(&of[0]), of[1])
        }
        Some((kind, of)) => format!("{kind}<{}>", idl_type(of)),
    }
}

/// A signature's function name.
fn name(signature: &str) -> &str {
    signature.split('(').next().unwrap_or(signature)
}

/// A review title: the package's name and the function, `Aave supply`.
fn title(package: &str, function: &str) -> String {
    let mut title = format!("{} {function}", package.replace('-', " "));
    title[..1].make_ascii_uppercase();
    title
}

/// ABI inputs as they are declared.
fn args(inputs: &[Param]) -> Vec<Value> {
    (inputs.iter())
        .map(|p| serde_json::to_value(p).unwrap_or_default())
        .collect()
}

/// Argument `i`'s name in `args`, an ABI input list; its position when
/// unnamed, as a check names it.
fn arg(args: &[Value], i: usize) -> String {
    match args.get(i).and_then(|a| a["name"].as_str()) {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => i.to_string(),
    }
}

/// Whether `value` holds an integer.
fn integer(value: &DynSolValue) -> bool {
    match value {
        DynSolValue::Uint(..) | DynSolValue::Int(..) => true,
        DynSolValue::Array(v) | DynSolValue::FixedArray(v) | DynSolValue::Tuple(v) => {
            v.iter().any(integer)
        }
        _ => false,
    }
}

impl Interface {
    fn parse(family: Family, bytes: &[u8]) -> Result<Self, String> {
        match family {
            Family::Evm => serde_json::from_slice(bytes)
                .map(Self::Abi)
                .map_err(|e| format!("not an ABI: {e}")),
            Family::Svm => Idl::from_json_slice(bytes)
                .map(Self::Idl)
                .map_err(|e| format!("not an IDL: {e}")),
        }
    }

    /// The function a `write` entry names: a name, or the full signature of
    /// an overloaded one.
    fn find(&self, name: &str) -> Result<Found, String> {
        match self {
            Self::Abi(abi) => {
                let matching: Vec<_> = abi
                    .functions()
                    .filter(|f| f.name == name || f.signature() == name)
                    .collect();
                let function = match matching.as_slice() {
                    [function] => *function,
                    [] => return Err(format!("write {name} is not a function in the ABI")),
                    overloads => {
                        let all: Vec<_> = overloads.iter().map(|f| f.signature()).collect();
                        return Err(format!(
                            "write {name} is overloaded; write one of {}",
                            all.join(", ")
                        ));
                    }
                };
                let slots = function
                    .inputs
                    .iter()
                    .enumerate()
                    .map(|(i, param)| {
                        let ty = param.resolve().map_err(|e| {
                            format!("argument {} type {}: {e}", param.name, param.ty)
                        })?;
                        Ok(Slot {
                            name: param.name.clone(),
                            at: Position::Arg(i),
                            path: Vec::new(),
                            kind: Kind::Evm(ty),
                        })
                    })
                    .collect::<Result<_, String>>()?;
                Ok(Found {
                    signature: function.signature(),
                    selector: format!("0x{}", hex::encode(function.selector())),
                    payable: function.state_mutability == StateMutability::Payable,
                    args: args(&function.inputs),
                    slots,
                    params: function.inputs.clone(),
                })
            }
            Self::Idl(idl) => {
                let instruction = idl
                    .instructions
                    .iter()
                    .find(|ix| ix.name == name)
                    .ok_or_else(|| format!("write {name} is not an instruction in the IDL"))?;
                let discriminator = idl
                    .instruction_discriminator(name)
                    .ok_or_else(|| format!("instruction {name} has no discriminator"))?;
                let mut accounts = Vec::new();
                flatten(&instruction.accounts, &mut accounts);
                let accounts = accounts.into_iter().enumerate().map(|(i, name)| Slot {
                    name,
                    at: Position::Account(i),
                    path: Vec::new(),
                    kind: Kind::Account,
                });
                let args = instruction.args.as_array().into_iter().flatten();
                let args = args.enumerate().map(|(i, arg)| Slot {
                    name: arg["name"].as_str().unwrap_or_default().to_owned(),
                    at: Position::Arg(i),
                    path: Vec::new(),
                    kind: Kind::Svm {
                        pubkey: matches!(arg["type"].as_str(), Some("pubkey" | "publicKey")),
                    },
                });
                Ok(Found {
                    signature: name.to_owned(),
                    selector: format!("0x{}", hex::encode(discriminator)),
                    payable: false,
                    args: instruction.args.as_array().cloned().unwrap_or_default(),
                    slots: accounts.chain(args).collect(),
                    params: Vec::new(),
                })
            }
        }
    }

    /// EVM view and pure functions.
    fn reads(&self) -> Vec<&Function> {
        let Self::Abi(abi) = self else {
            return Vec::new();
        };
        abi.functions()
            .filter(|f| {
                matches!(
                    f.state_mutability,
                    StateMutability::View | StateMutability::Pure
                )
            })
            .collect()
    }
}

impl Found {
    /// An argument, an account, or an EVM tuple field (`arg.field`).
    /// Unnamed arguments use their position. Ambiguous names do not resolve.
    fn slot(&self, name: &str) -> Option<Slot> {
        if let Some((arg, fields)) = name.split_once('.') {
            let top = self.slot(arg)?;
            let Position::Arg(i) = top.at else {
                return None;
            };
            let mut param = self.params.get(i)?;
            let mut path = Vec::new();
            for field in fields.split('.') {
                let at = param.components.iter().position(|c| c.name == field)?;
                path.push(at);
                param = &param.components[at];
            }
            return Some(Slot {
                name: name.to_owned(),
                at: top.at,
                path,
                kind: Kind::Evm(param.resolve().ok()?),
            });
        }
        let mut named = self.slots.iter().filter(|s| s.name == name);
        match (named.next(), named.next()) {
            (Some(slot), None) => Some(slot.clone()),
            (Some(_), Some(_)) => None,
            (None, _) => {
                let i: usize = name.parse().ok()?;
                self.slots
                    .iter()
                    .find(|s| s.at == Position::Arg(i) && s.name.is_empty())
                    .cloned()
            }
        }
    }
}

impl Slot {
    /// `$wallet` and `$<label>` go where an address goes (`$wallet` also on
    /// an EVM `bytes32`); `$<label>` must be deployed on every chain this
    /// contract is; `$nonzero` is for EVM values; an exact value must be one
    /// of the type (of an array's items); `token_owner` is for Solana
    /// accounts; a list is any of these but `token_owner`.
    fn accepts(
        &self,
        expect: &Expect,
        address: &BTreeMap<String, String>,
        onchain: &BTreeMap<String, Contract>,
    ) -> Result<(), String> {
        let reference = |text: &str| -> Result<bool, String> {
            let Some(target) = text.strip_prefix('$') else {
                return Ok(false);
            };
            if target != "wallet" {
                let contract = onchain
                    .get(target)
                    .ok_or_else(|| format!("{text} names no [onchain] label"))?;
                if let Some(chain) = address.keys().find(|c| !contract.address.contains_key(*c)) {
                    return Err(format!("{text} has no address on {chain}"));
                }
            }
            Ok(true)
        };
        let item = match &self.kind {
            Kind::Evm(ty) => {
                let mut item = ty;
                while let DynSolType::Array(inner) | DynSolType::FixedArray(inner, _) = item {
                    item = inner;
                }
                Some(item)
            }
            _ => None,
        };
        let literal = match expect {
            Expect::Any(options) => {
                if options.is_empty() {
                    return Err("an empty list allows nothing".into());
                }
                for option in options {
                    if matches!(option, Expect::TokenOwner(_) | Expect::Any(_)) {
                        return Err("a list holds values, not token_owner or lists".into());
                    }
                    self.accepts(option, address, onchain)?;
                }
                return Ok(());
            }
            Expect::TokenOwner(owner) => {
                return match self.kind {
                    Kind::Account if reference(&owner.token_owner)? => Ok(()),
                    Kind::Account => Err("token_owner must be $wallet or $<label>".into()),
                    _ => Err("token_owner is for Solana accounts".into()),
                };
            }
            Expect::Text(text) if text == ArgCheck::NONZERO => {
                return match item {
                    Some(DynSolType::Tuple(_) | DynSolType::CustomStruct { .. }) => {
                        Err(format!("{text} needs a scalar; name a tuple field"))
                    }
                    Some(_) => Ok(()),
                    None => Err(format!("{text} is for EVM arguments")),
                };
            }
            Expect::Text(text) if reference(text)? => {
                return match (&self.kind, item) {
                    (Kind::Account | Kind::Svm { pubkey: true }, _)
                    | (_, Some(DynSolType::Address)) => Ok(()),
                    (_, Some(DynSolType::FixedBytes(32))) if text == ArgCheck::WALLET => Ok(()),
                    _ => Err(format!("{text} needs an address argument")),
                };
            }
            Expect::Text(text) => text.clone(),
            Expect::Integer(n) => n.to_string(),
            Expect::Bool(b) => b.to_string(),
        };
        match (&self.kind, item) {
            (_, Some(ty)) => ty
                .coerce_str(&literal)
                .map(drop)
                .map_err(|e| format!("{literal:?} is not a {ty}: {e}")),
            (Kind::Account | Kind::Svm { pubkey: true }, _) => {
                checked_address(Family::Svm, &literal).map(drop)
            }
            _ => Ok(()),
        }
    }
}

/// The IDL accounts in order, composite groups inlined.
fn flatten(accounts: &Value, out: &mut Vec<String>) {
    for account in accounts.as_array().into_iter().flatten() {
        match account.get("accounts") {
            Some(inner) => flatten(inner, out),
            None => out.push(account["name"].as_str().unwrap_or_default().to_owned()),
        }
    }
}

/// Whether `value` is a whole address of `family`: `0x` and 40 hex digits,
/// or base58 of 32 bytes.
pub fn is_address(family: Family, value: &str) -> bool {
    match family {
        Family::Evm => value
            .strip_prefix("0x")
            .is_some_and(|hex| hex.len() == 40 && hex.bytes().all(|b| b.is_ascii_hexdigit())),
        Family::Svm => bs58::decode(value).into_vec().is_ok_and(|b| b.len() == 32),
    }
}

/// An EVM address (lowercased) or a Solana one.
fn checked_address(family: Family, value: &str) -> Result<String, String> {
    if !is_address(family, value) {
        return Err(format!("{value:?} is not an {} address", word(family)));
    }
    Ok(match family {
        Family::Evm => value.to_ascii_lowercase(),
        Family::Svm => value.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guards::EvaluatorIds;

    struct SharedToken;

    impl Catalogue for SharedToken {
        fn load(&self) -> anyhow::Result<()> {
            EvaluatorIds.load()
        }

        fn deployments(&self, id: &str, rows: &[SupportedAction]) -> anyhow::Result<()> {
            EvaluatorIds.deployments(id, rows)
        }

        fn shared_transfer(&self, _: u64, _: &str, selector: &str) -> bool {
            selector == "a9059cbb"
        }

        fn has_row(&self, _: u64, _: &str, selector: &str) -> bool {
            selector == "095ea7b3"
        }

        fn verifies(&self, id: &str, chain: u64, target: &str, selector: &str) -> bool {
            EvaluatorIds.verifies(id, chain, target, selector)
        }

        fn verifies_ix(&self, id: &str, program: &str, data: &[u8]) -> bool {
            EvaluatorIds.verifies_ix(id, program, data)
        }
    }

    #[test]
    fn shared_token_transfers_and_approvals_allow_warnings_only() {
        let abi = JsonAbi::parse([
            "function transfer(address to,uint256 amount)",
            "function approve(address to,uint256 amount)",
        ])
        .unwrap();
        let members = [(
            "abi/token.json".to_owned(),
            serde_json::to_vec(&abi).unwrap(),
        )]
        .into();
        for name in ["transfer", "approve"] {
            let mut contract: Contract = toml::from_str(&format!(
                r#"address = {{ base = "0x1111111111111111111111111111111111111111" }}
                write = ["{name}"]
                warn.{name} = {{ amount = "$nonzero" }}"#,
            ))
            .unwrap();
            let compile = |contract| {
                let onchain = [("token".to_owned(), contract)].into();
                Descriptor::compile(
                    &onchain,
                    &["base".into()],
                    &members,
                    crate::display::Grammar::V1_1,
                )?
                .guards("local/demo", &members, &SharedToken)
            };
            let guards = compile(contract.clone()).unwrap();
            assert_eq!(
                guards.writes[0].checks.as_ref().unwrap()[0].action,
                TableAction::Warn
            );
            contract.check = std::mem::take(&mut contract.warn);
            let error = compile(contract).unwrap_err();
            assert!(error.contains("Aomi's catalogue has this token"), "{error}");
        }
    }

    use crate::display::Token;

    struct Host;

    impl Lookup for Host {
        fn chain_name(&self, _: &str) -> Option<String> {
            Some("Base".into())
        }
        fn wallet(&self, _: &str, _: &str) -> Option<String> {
            None
        }
        fn token(&self, _: &str, _: &str) -> Option<Token> {
            Some(Token {
                symbol: "USDC".into(),
                name: "USD Coin".into(),
                decimals: 6,
                icon: None,
            })
        }
        fn token_by_symbol(&self, _: &str, _: &str) -> Option<(String, Token)> {
            None
        }
        fn native(&self, _: &str) -> Option<Token> {
            None
        }
        fn contract(&self, _: &str, _: &str) -> Option<String> {
            None
        }
        fn decimals(&self, _: &str, _: &str) -> Option<u8> {
            None
        }
    }

    /// RV-SDK4 C5: the check resolves the bindings and titles once, and
    /// every render reads them; a stored deployment resolves at its first
    /// display, then reuses that.
    #[test]
    fn display_reads_what_the_check_resolved() {
        let abi = r#"[{ "type": "function", "name": "pay", "stateMutability": "nonpayable", "outputs": [],
            "inputs": [{ "name": "token", "type": "address" }, { "name": "amount", "type": "uint256" }] }]"#;
        let contract: Contract = serde_json::from_value(serde_json::json!({
            "address": { "base": "0x3333333333333333333333333333333333333333" },
            "write": ["pay"],
            "title": { "pay": "Pay {amount} {token}" },
            "amounts": { "amount": "token" },
        }))
        .unwrap();
        let onchain = BTreeMap::from([("pool".to_owned(), contract.clone())]);
        let members = BTreeMap::from([("abi/pool.json".to_owned(), abi.as_bytes().to_vec())]);
        let chains = ["base".to_owned()];
        let checked = Deployment::compile(
            "pool",
            &contract,
            &onchain,
            &chains,
            &members,
            Grammar::V1_1,
        )
        .unwrap();
        let data = {
            let pay = Function::parse("pay(address,uint256)").unwrap();
            let token = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"
                .parse()
                .unwrap();
            let values = [
                DynSolValue::Address(token),
                DynSolValue::Uint(U256::from(1_500_000u32), 256),
            ];
            let mut data = pay.selector().to_vec();
            data.extend(DynSolValue::Tuple(values.to_vec()).abi_encode_params());
            data
        };
        assert!(checked.resolved.0.get().is_some(), "resolved at the check");
        let stored: Deployment =
            serde_json::from_value(serde_json::to_value(&checked).unwrap()).unwrap();
        assert!(stored.resolved.0.get().is_none(), "never stored");
        for d in [&checked, &stored] {
            let first = d.display_call("base", &data, None, &Host).unwrap();
            assert_eq!(first.title.as_deref(), Some("Pay 1.5 USDC"));
            let resolved = std::ptr::from_ref(d.resolved.0.get().unwrap());
            let view = d.write_view(&d.writes[0]).unwrap();
            assert!(matches!(view, Cow::Borrowed(_)), "the resolved view");
            assert!(matches!(
                view.fields.slot("amount").and_then(|s| s.role.as_ref()),
                Some(Role::Amount { .. })
            ));
            d.display_call("base", &data, None, &Host).unwrap();
            assert!(std::ptr::eq(d.shown().unwrap(), resolved), "resolved once");
        }
        // A deployment-wide field changed since: every view resolves afresh.
        let mut changed = checked.clone();
        changed.amounts.clear();
        assert!(changed.shown().is_none());
        let view = changed.write_view(&changed.writes[0]).unwrap();
        assert!(matches!(view, Cow::Owned(_)));
        assert!(view.fields.slot("amount").unwrap().role.is_none());
        assert_eq!(checked, stored);
    }
}
