//! Contract facts (D2): the `contracts` of `aomi.yaml`,
//! each beside its interface file (D3), and the one `descriptor.json` they
//! compile to at pack time. Everything downstream reads the descriptor.

use std::collections::BTreeMap;

use crate::guards::package::{Spender, TableAction, TokenStandard};
use crate::guards::svm::SvmAction;
use crate::guards::{ArgCheck, Catalogue, PackageGuards, SupportedAction, Wanted};
use alloy_dyn_abi::{DynSolType, DynSolValue, Specifier};
use alloy_json_abi::{Function, JsonAbi, Param, StateMutability};
use alloy_primitives::U256;
use alloy_primitives::utils::format_ether;
use aomi_idl::Idl;
use aomi_sandbox::{Chain, Family};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::vocabulary::{CHAINS, wildcard_family, word};

pub(crate) const DESCRIPTOR: &str = "descriptor.json";

/// One `[contracts.<label>]`: a contract with `abi/<label>.json` or a program
/// with `idl/<label>.json`. An entry that is only an address, such as a token
/// another entry's `approval_spender` names, needs no interface file.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    /// The deployment on each chain, by chain name. Empty for a contract a
    /// `claim` rule finds.
    #[serde(default)]
    pub address: BTreeMap<String, String>,
    /// The name a person sees, such as `"Aave V3 Pool"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The interface file when not `abi/<label>.json` (`idl/<label>.json` on
    /// Solana): a `.json` path in the package, which entries may share.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    /// Path of an SVG for the contract; the package icon when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// For a contract found by a rule instead of fixed addresses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<Claim>,
    /// The functions or instructions the package stages. An overloaded
    /// function is written with its full signature.
    #[serde(default)]
    pub write: Vec<String>,
    /// The tokens this contract may be approved for: `true`, or by standard
    /// the labels of `[contracts]` entries.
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
    /// The package's own Rust guard, by name, for what `check` cannot say.
    pub verify: Option<String>,
    /// The title a person sees for each write, a few words such as
    /// `"Supply {asset}"`. `{arg}` names a token-address argument and shows
    /// as the token's symbol from a curated list; when it cannot, the title
    /// is the words before the first `{`. Unset, the title is the package
    /// and the function.
    #[serde(default)]
    pub title: BTreeMap<String, String>,
    /// The entry is a token: `"aomi/tokens"`, whose release names it, or its
    /// own facts when the package's protocol issues it (`aomi.yaml` `tokens`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<TokenEntry>,
}

/// The package that names the tokens many packages use; a token entry
/// pointing to it takes its symbol, name, decimals and icon from there.
pub const TOKEN_REGISTRY: &str = "aomi/tokens";

/// The address of a chain's native coin (ETH, SOL): an entry whose every
/// address is this is that chain's native coin, declared by the token
/// registry with its own facts.
pub const NATIVE: &str = "native";

/// The token tags a definition may carry.
pub const TOKEN_TAGS: [&str; 5] = ["usd-stable", "policy", "wrapped", "bridged", "debt"];

/// What a contract entry says about the token at its addresses. The
/// descriptor carries it, so the release's envelope (and its approval)
/// binds every token fact: address, decimals, price rule.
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
    /// One number, or one per chain of its addresses; the descriptor always
    /// has them per chain. The host holds them to the chain at approval.
    pub decimals: Decimals,
    /// Path of a monochrome SVG.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The label of the token it is a claim on (aUSDC: `usdc`), or a
    /// reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underlying: Option<String>,
    /// Any of [`TOKEN_TAGS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// How it is priced: `"market"`, `{ "market": id }`, `{ "rate": function }`
    /// or `{ "oracle": { chain: feed } }`; unset is the market.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<Value>,
    /// A native coin's token interface: the label of the token whose
    /// addresses hold the same balance (Arc's USDC at `0x3600…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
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

/// How Aomi finds contracts that have no fixed address: exactly one of
/// `address`, `parent`, `nft`, `account` and `api`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    /// With `address` or `parent`: use this rule only after every more specific
    /// one has said no.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fallback: bool,
    /// These exact contracts: `label.function`, a function without arguments
    /// that returns `address[]`, or a list of addresses by chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<AddressRule>,
    /// The label of the factory or registry that made them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// With `parent`: its function that takes an address and returns whether it
    /// made it. Without one, the package's reader decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    /// The label of an NFT contract. Each NFT a person owns there is a
    /// position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nft: Option<String>,
    /// Solana accounts of one type that belong to the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountRule>,
    /// `rust`: the package's reader asks an API which contracts there are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum AddressRule {
    /// `label.function`.
    Function(String),
    /// By chain name, the addresses.
    Listed(BTreeMap<String, Vec<String>>),
}

/// Solana accounts that belong to a person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AccountRule {
    /// The label of the program that owns the accounts.
    pub program: String,
    /// The account's type in the program's IDL.
    #[serde(rename = "type")]
    pub kind: String,
    /// The account's field that holds the person's wallet.
    pub owner: String,
}

impl Claim {
    /// The rule's name; an error unless there is exactly one.
    pub fn rule(&self) -> Result<&'static str, String> {
        let rules: Vec<&'static str> = [
            ("address", self.address.is_some()),
            ("parent", self.parent.is_some()),
            ("nft", self.nft.is_some()),
            ("account", self.account.is_some()),
            ("api", self.api.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, set)| set.then_some(name))
        .collect();
        match rules.as_slice() {
            [one] if self.fallback && !matches!(*one, "address" | "parent") => {
                Err("claim.fallback requires an address or parent".into())
            }
            [one] => Ok(one),
            _ => Err("claim: pick one of address, parent, nft, account, api".into()),
        }
    }
}

/// The tokens a contract may be approved for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Approvals {
    /// `true`: any ERC-20 Aomi's catalogue has on the chain.
    Known(bool),
    Tokens(Tokens),
}

/// Token labels by standard. Each counts on the chains it has an address on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tokens {
    /// Labels of ERC-20 tokens it may be approved for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub erc20: Vec<String>,
    /// Labels of ERC-721 collections it may be approved for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub erc721: Vec<String>,
    /// Labels of ERC-1155 collections it may be approved for.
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
/// contract on the same chain), `"$package"` (any contract of this package
/// on it), `"$nonzero"`, an exact value, a range `min..=max` on an integer,
/// `0x` hex with `$wallet` or `$any(n)` (any `n` bytes) in it on `bytes`, a
/// limit, or a list of these, any one of which will do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Expect {
    Text(String),
    Integer(i64),
    Bool(bool),
    // Before `TokenOwner`, which serde would also read from a one-item list.
    /// Any one of these.
    Any(Vec<Expect>),
    /// Solana: a token account whose owner is `$wallet` or `$<label>`.
    TokenOwner(TokenOwner),
    Max(Max),
    Within(Within),
    SameAs(SameAs),
}

/// `{ max: 1000 }`: an EVM amount of at most this, in base units.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Max {
    /// The largest amount allowed, in base units. Quote a number above
    /// 18446744073709551615.
    pub max: Amount,
}

/// A number, as text when it is larger than 64 bits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Amount {
    Number(u64),
    Text(String),
}

impl Amount {
    fn read(&self) -> Result<U256, String> {
        match self {
            Self::Number(n) => Ok(U256::from(*n)),
            Self::Text(text) => U256::from_str_radix(text, 10)
                .map_err(|_| format!("max {text:?} is not a whole number")),
        }
    }
}

/// `{ within: 30m }`: an EVM deadline, in unix seconds, that has not passed
/// and is at most this far ahead (`s`, `m`, `h` or `d`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Within {
    /// How far ahead the deadline may be: a number and `s`, `m`, `h` or `d`.
    pub within: String,
}

impl Within {
    fn seconds(&self) -> Result<u64, String> {
        let text = &self.within;
        let units = [('s', 1), ('m', 60), ('h', 3_600), ('d', 86_400)];
        (units.into_iter())
            .find_map(|(unit, size)| Some((text.strip_suffix(unit)?, size)))
            .and_then(|(n, size)| n.parse::<u64>().ok()?.checked_mul(size))
            .filter(|seconds| *seconds > 0)
            .ok_or_else(|| format!("within {text:?} is not a time such as 30m or 2h"))
    }
}

/// `{ same_as: desc.srcToken }`: the value of another argument of the call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SameAs {
    /// The other argument, by name or path, such as `order.token`.
    pub same_as: String,
}

/// Words a `$` reference uses, so no label may be one.
pub(crate) const RESERVED: [&str; 3] = ["wallet", "nonzero", "package"];

/// Who a Solana token account must belong to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenOwner {
    /// `$wallet`, or `$<label>` for one of your programs.
    pub token_owner: String,
}

/// `descriptor.json`: every `[contracts]` entry resolved against its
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
    /// The package's own Rust guard, by name.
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<Claim>,
    /// The token at its addresses, own decimals per chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<TokenEntry>,
    /// Native writes use bincode framing. Older descriptors default to Borsh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction_format: Option<aomi_idl::SchemaFormat>,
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
    pub(crate) fn family(&self) -> Option<Family> {
        let Some(chain) = self.address.keys().next() else {
            // A claimed contract: its interface file says, or its rule.
            return match (&self.interface, &self.claim) {
                (Some(path), _) if path.starts_with("idl/") => Some(Family::Svm),
                (Some(_), _) => Some(Family::Evm),
                (None, Some(claim)) if claim.account.is_some() => Some(Family::Svm),
                (None, Some(_)) => Some(Family::Evm),
                (None, None) => None,
            };
        };
        CHAINS
            .iter()
            .find(|(name, ..)| name == chain)
            .map(|(_, family, _)| *family)
    }

    /// The interface file's path: `interface`, else by the family of its chains.
    pub(crate) fn interface(&self, label: &str) -> Option<String> {
        if let Some(path) = &self.interface {
            return Some(path.clone());
        }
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
            label if label.is_empty() || RESERVED.contains(&label) => "contract".into(),
            label => label.into(),
        }
    }

    /// The `aomi.yaml` entry under `contracts:` with its addresses, as a
    /// lookup returns it for an author to paste and `contracts add` writes it.
    pub fn reference(label: &str, address: &BTreeMap<String, String>) -> String {
        let address: Vec<_> = address
            .iter()
            .map(|(chain, address)| format!("{chain}: {address:?}"))
            .collect();
        format!("  {label}:\n    addresses: {{ {} }}\n", address.join(", "))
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

/// The tokens a release of [`TOKEN_REGISTRY`] lists, by chain and address
/// (normalized as [`PackageManifest::token_deployments`](crate::PackageManifest::token_deployments)
/// does), each as its reference (`aomi/tokens:usdc`): what the release check
/// holds other packages' tokens against. The host builds it from the
/// registry's live verified release ([`TokenRegistry::of`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TokenRegistry {
    pub listed: BTreeMap<(String, String), String>,
}

impl TokenRegistry {
    /// The tokens `descriptor`, the registry release's, defines; native
    /// coins (address [`NATIVE`]) have no address to hold anything to.
    pub fn of(descriptor: &Descriptor) -> Result<Self, String> {
        let mut listed = BTreeMap::new();
        for (label, d) in &descriptor.contracts {
            let Some(TokenEntry::Own(_)) = &d.token else {
                continue;
            };
            for (chain, address) in d.address.iter().filter(|(_, a)| *a != NATIVE) {
                let normal = match d.family {
                    Family::Evm => address.to_ascii_lowercase(),
                    Family::Svm => address.clone(),
                };
                let reference = format!("{TOKEN_REGISTRY}:{label}");
                if let Some(other) = listed.insert((chain.clone(), normal), reference)
                    && other != format!("{TOKEN_REGISTRY}:{label}")
                {
                    return Err(format!(
                        "tokens.{label}: {address} on {chain} is also {other}"
                    ));
                }
            }
        }
        Ok(Self { listed })
    }

    /// Whether it lists no token deployment.
    pub fn is_empty(&self) -> bool {
        self.listed.is_empty()
    }

    /// Whether it lists a token at `address` on `chain`.
    fn lists(&self, chain: &str, family: Family, address: &str) -> bool {
        let normal = match family {
            Family::Evm => address.to_ascii_lowercase(),
            Family::Svm => address.to_owned(),
        };
        self.listed.contains_key(&(chain.to_owned(), normal))
    }

    /// Each `"aomi/tokens"` reference of `descriptor` is a token this
    /// registry lists, at each of its addresses.
    pub fn check_references(&self, descriptor: &Descriptor) -> Result<(), String> {
        for (label, d) in &descriptor.contracts {
            let Some(TokenEntry::Registry(_)) = &d.token else {
                continue;
            };
            for (chain, address) in &d.address {
                if !self.lists(chain, d.family, address) {
                    return Err(format!(
                        "contracts.{label}: {TOKEN_REGISTRY} has no token at {address} on {chain}"
                    ));
                }
            }
        }
        Ok(())
    }
}

impl Descriptor {
    /// Resolves every contract against its interface file in `members`: the
    /// labels, chains (inside `chains`), addresses, writes and checks
    /// are checked here, so a typo fails the build.
    pub(crate) fn compile(
        contracts: &BTreeMap<String, Contract>,
        chains: &[String],
        members: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Self, String> {
        let mut deployments = BTreeMap::new();
        for (label, contract) in contracts {
            let deployment = Deployment::compile(label, contract, contracts, chains, members)
                .map_err(|e| format!("[contracts.{label}] {e}"))?;
            deployments.insert(label.clone(), deployment);
        }
        let descriptor = Self {
            contracts: deployments,
        };
        descriptor.check_natives(chains)?;
        Ok(descriptor)
    }

    /// The labels of its native coins, each with its chains.
    pub fn natives(&self) -> impl Iterator<Item = (&str, &Deployment)> {
        (self.contracts.iter())
            .filter(|(_, d)| d.address.values().any(|a| a == NATIVE))
            .map(|(label, d)| (label.as_str(), d))
    }

    /// A package that declares native coins (the token registry) serves
    /// every chain of `chains` with exactly one: a served chain without its
    /// native coin is refused.
    fn check_natives(&self, chains: &[String]) -> Result<(), String> {
        if self.natives().next().is_none() {
            return Ok(());
        }
        let served = CHAINS.iter().filter(|(name, family, _)| {
            (chains.iter()).any(|c| c == name || wildcard_family(c) == Some(*family))
        });
        for (chain, ..) in served {
            let labels: Vec<&str> = (self.natives())
                .filter(|(_, d)| d.address.contains_key(*chain))
                .map(|(label, _)| label)
                .collect();
            match labels[..] {
                [_] => {}
                [] => return Err(format!("natives: {chain} is served but has no native coin")),
                _ => {
                    return Err(format!(
                        "natives: {chain} has two native coins ({})",
                        labels.join(", ")
                    ));
                }
            }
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

    /// The file in `format`. None has `types` or `read_args`.
    fn file(&self, members: &BTreeMap<String, Vec<u8>>, format: Format) -> Vec<u8> {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        for (label, d) in &self.contracts {
            let file = &mut value["contracts"][label];
            if let Some(file) = file.as_object_mut() {
                file.remove("types");
                file.remove("read_args");
                file.remove("instruction_format");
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
    /// each cluster, with its checks, native-value policy and Rust guard.
    /// Solana checks are `$wallet` accounts and `token_owner = "$wallet"` so
    /// far.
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
        for (label, d) in &self.contracts {
            let guard_id = format!("{package}/{label}");
            // Only an entry without writes has no interface.
            let path = d.interface.as_deref().unwrap_or_default();
            let interface = match d.family {
                Family::Evm if !path.is_empty() => Some(
                    Interface::parse(Family::Evm, &members[path])
                        .map_err(|e| format!("{path}: {e}"))?,
                ),
                _ => None,
            };
            let approvals = d.approval_spender.each();
            if d.family == Family::Svm && !approvals.is_empty() {
                return Err(format!(
                    "[contracts.{label}] approval_spender is for EVM contracts"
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
                        "[contracts.{label}] check {}.{}: a guard cannot check this yet",
                        write.name, check.name
                    )
                };
                let Some(interface @ Interface::Abi(abi)) = &interface else {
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
                    for (chain, program) in &d.address {
                        let cluster = cluster(chain)
                            .ok_or_else(|| format!("[contracts.{label}] {chain} has no cluster"))?;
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
                let found = interface.find(&write.name)?;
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
                        let mut expect = Vec::new();
                        for option in options {
                            let wanted = match option {
                                Expect::Text(text) => match text.strip_prefix('$') {
                                    Some("wallet") => Wanted::Wallet,
                                    Some("nonzero") => Wanted::Nonzero,
                                    Some("package") => {
                                        let own = (self.contracts.values())
                                            .filter_map(|d| d.address.get(chain))
                                            .filter(|address| *address != NATIVE);
                                        expect.extend(own.cloned());
                                        continue;
                                    }
                                    Some(label) => {
                                        Wanted::Exact(self.contracts[label].address[chain].clone())
                                    }
                                    None => Wanted::Exact(text.clone()),
                                },
                                Expect::Integer(n) => Wanted::Exact(n.to_string()),
                                Expect::Bool(b) => Wanted::Exact(b.to_string()),
                                Expect::Max(Max { max }) => Wanted::Max(max.read()?),
                                Expect::Within(within) => Wanted::Within(within.seconds()?),
                                Expect::SameAs(SameAs { same_as }) => match found.slot(same_as) {
                                    Some(Slot {
                                        at: Position::Arg(arg),
                                        path,
                                        ..
                                    }) => Wanted::Same(arg, path),
                                    _ => return Err(unsupported(check)),
                                },
                                Expect::TokenOwner(_) | Expect::Any(_) => {
                                    return Err(unsupported(check));
                                }
                            };
                            expect.push(wanted.to_string());
                        }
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
                            "calls.{label} {}: Aomi's catalogue has this token on {chain}, so a rule here would refuse everyone's transfers of it; remove it",
                            write.name
                        ));
                    }
                    if ["095ea7b3", "87517c45"].contains(&selector)
                        && blocks
                        && catalogue.has_row(chain_id, address, selector)
                    {
                        return Err(format!(
                            "calls.{label} {}: Aomi's catalogue has this token on {chain}, so a rule here would refuse every other approval of it; remove it and write spender: [{label}] under calls of the contract that spends it",
                            write.name
                        ));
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
                        checks: Some(checks),
                        verify: d.verify.clone(),
                    });
                }
            }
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

    /// The review of a call to contract `label` on `chain`, decoded: the
    /// call with its named arguments, addresses as their labels or `wallet`,
    /// and any native value (`pool.supply(asset: usdc, ...); integers in
    /// base units`). `None` for a call that is none of its writes or does
    /// not decode.
    pub fn review(
        &self,
        label: &str,
        chain: &str,
        data: &[u8],
        value: &str,
        wallet: &str,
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
        Some(details.join("; "))
    }

    /// The review of a Solana instruction to program `label`: its arguments
    /// decoded from the IDL with the accounts its checks name, or their raw
    /// bytes with a note that they did not decode. `None` for any other
    /// instruction.
    pub fn review_ix(
        &self,
        label: &str,
        accounts: &[String],
        data: &[u8],
        wallet: &str,
    ) -> Option<String> {
        let d = self.contracts.get(label)?;
        let program = d.address.get("solana")?;
        // A descriptor retains only the package's declared writes.
        let instructions = d
            .writes
            .iter()
            .filter_map(|write| {
                let prefix = hex::decode(write.selector.strip_prefix("0x")?).ok()?;
                Some(aomi_idl::InstructionSchema {
                    name: write.name.clone(),
                    prefix,
                    args: Some(write.args.clone()),
                    accounts: Some(Vec::new()),
                    remaining: Some(true),
                    data_len: None,
                    wrapper: None,
                })
            })
            .collect();
        let schema = aomi_idl::ProgramSchema {
            program_id: program.clone(),
            format: d
                .instruction_format
                .unwrap_or(aomi_idl::SchemaFormat::Anchor),
            types: d.types.clone(),
            instructions,
        };
        let ix = schema.decode_instruction(&[], data);
        let name = ix.name?;
        let write = d.writes.iter().find(|write| write.name == name)?;
        let decoded = (ix.status == aomi_idl::DecodeStatus::Decoded)
            .then_some(ix.args)
            .flatten();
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
        Some(details)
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
    /// The write `calldata` calls, by its selector: its position.
    fn write_at(&self, calldata: &[u8]) -> Option<usize> {
        let selector = format!("0x{}", hex::encode(calldata.get(..4)?));
        self.writes.iter().position(|w| w.selector == selector)
    }

    /// Whether it is deployed at `address` on `chain`: an EVM address in any
    /// case, a Solana key exactly.
    pub fn is_at(&self, chain: &str, address: &str) -> bool {
        self.address.get(chain).is_some_and(|a| match self.family {
            Family::Evm => a.eq_ignore_ascii_case(address),
            Family::Svm => a == address,
        })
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
        contracts: &BTreeMap<String, Contract>,
        chains: &[String],
        members: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Self, String> {
        if contract.address.is_empty() && contract.claim.is_none() {
            return Err("has neither addresses nor a claim rule".into());
        }
        if !contract.address.is_empty() && contract.claim.is_some() {
            return Err("has both addresses and a claim rule; pick one".into());
        }
        let family = contract
            .family()
            .ok_or("address names no known chain; use chain names such as ethereum or solana")?;
        if let Some(claim) = &contract.claim {
            claim.check(contracts, chains, members)?;
        }
        let native = contract.address.values().any(|a| a == NATIVE);
        if native {
            let own_token = matches!(contract.token, Some(TokenEntry::Own(_)));
            if contract.address.values().any(|a| a != NATIVE) {
                return Err(format!("a native coin is {NATIVE} on every chain it names"));
            }
            if !own_token || !contract.address_only() || contract.interface.is_some() {
                return Err(format!(
                    "a native coin ({NATIVE}) is a token definition only: no interface, write or guard"
                ));
            }
        }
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
            let value = match native {
                true => NATIVE.to_owned(),
                false => checked_address(family, value)?,
            };
            address.insert(chain.clone(), value);
        }
        if let Some(guard) = &contract.verify
            && !is_guard_name(guard)
        {
            return Err(format!(
                "guard {guard:?}: a guard's name is [a-z0-9_], at most 40 characters"
            ));
        }
        for (_, token) in contract.approval_spender.each() {
            let Some(token) = token else { continue };
            let entry = contracts
                .get(token)
                .ok_or_else(|| format!("approval_spender {token} is not a [contracts] label"))?;
            if !entry.address.keys().any(|c| address.contains_key(c)) {
                return Err(format!("approval_spender {token} shares no chain with it"));
            }
        }
        let path = (contract.interface.clone()).unwrap_or_else(|| interface(family, label));
        if contract.interface.is_some() && !path.ends_with(".json") {
            return Err(format!("interface {path} is not a .json file"));
        }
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
        if let Some(e) = contract.title.keys().find_map(|n| unwritten("title", n)) {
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
                    slot.accepts(expect, &contract.address, contracts, &found)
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
            let title = match contract.title.get(name) {
                None => None,
                Some(title) => {
                    let words = plain(title);
                    if words.is_empty() || title.contains('\n') || title.chars().count() > 48 {
                        return Err(format!(
                            "title {name}: a few words on one line, at most 48 characters, that start with a word"
                        ));
                    }
                    for arg in placeholders(title)? {
                        let slot = found.slot(arg).ok_or_else(|| {
                            format!("title {name}: {{{arg}}} is not one of its arguments")
                        })?;
                        if !slot.path.is_empty() {
                            return Err(format!(
                                "title {name}: {{{arg}}} must name a top-level argument"
                            ));
                        }
                        if !matches!(
                            slot.kind,
                            Kind::Evm(DynSolType::Address) | Kind::Svm { pubkey: true }
                        ) {
                            return Err(format!("title {name}: {{{arg}}} is not an address"));
                        }
                    }
                    Some(title.clone())
                }
            };
            writes.push(Write {
                name: name.clone(),
                args: found.args,
                signature: found.signature,
                selector: found.selector,
                native_value,
                checks,
                title,
            });
        }
        let reads = interface.as_ref().map(Interface::reads).unwrap_or_default();
        let token = (contract.token.as_ref())
            .map(|token| {
                let reads: Vec<String> = reads.iter().map(|f| f.signature()).collect();
                compile_token(label, token, &address, &reads, contracts)
            })
            .transpose()?;
        Ok(Self {
            family,
            address,
            approval_spender: contract.approval_spender.clone(),
            verify: contract.verify.clone(),
            reads: reads.iter().map(|f| f.signature()).collect(),
            read_args: reads.iter().map(|f| args(&f.inputs)).collect(),
            writes,
            instruction_format: match &interface {
                Some(Interface::Idl(idl)) if idl.framework == aomi_idl::Framework::Native => {
                    Some(aomi_idl::SchemaFormat::Native)
                }
                _ => None,
            },
            types: match &interface {
                Some(Interface::Idl(idl)) => idl.types.clone(),
                _ => Vec::new(),
            },
            interface: interface.map(|_| path),
            name: contract.name.clone(),
            icon: contract.icon.clone(),
            claim: contract.claim.clone(),
            token,
        })
    }
}

/// Checks `token` on the entry `label` at `address` (with `reads`, its
/// ABI's view functions) and returns it as the descriptor keeps it: own
/// decimals per chain.
fn compile_token(
    label: &str,
    token: &TokenEntry,
    address: &BTreeMap<String, String>,
    reads: &[String],
    contracts: &BTreeMap<String, Contract>,
) -> Result<TokenEntry, String> {
    let own = match token {
        TokenEntry::Registry(id) if id == TOKEN_REGISTRY => return Ok(token.clone()),
        TokenEntry::Registry(id) => {
            return Err(format!(
                "token {id:?}: a reference by address is \"{TOKEN_REGISTRY}\"; a token of this package is {{ symbol, name, decimals }}"
            ));
        }
        TokenEntry::Own(own) => own,
    };
    if address.is_empty() {
        return Err("token: a token needs addresses, not a claim rule".into());
    }
    let symbol = &own.symbol;
    if !(1..=16).contains(&symbol.len())
        || !(symbol.bytes()).all(|b| b.is_ascii_alphanumeric() || b"._+$-".contains(&b))
    {
        return Err(format!(
            "token symbol {symbol:?}: 1 to 16 ASCII letters, digits or . _ + $ -"
        ));
    }
    let name = &own.name;
    if !(1..=40).contains(&name.chars().count())
        || name.trim() != name
        || name.chars().any(char::is_control)
    {
        return Err(format!(
            "token name {name:?}: 1 to 40 characters on one line, without surrounding spaces"
        ));
    }
    let decimals: BTreeMap<String, u8> = match &own.decimals {
        Decimals::All(n) => address.keys().map(|c| (c.clone(), *n)).collect(),
        Decimals::PerChain(each) => {
            if !each.keys().eq(address.keys()) {
                return Err(format!(
                    "token decimals: one per chain of its addresses ({}), or one number",
                    address.keys().cloned().collect::<Vec<_>>().join(", ")
                ));
            }
            each.clone()
        }
    };
    if let Some((chain, n)) = decimals.iter().find(|(_, n)| **n > 36) {
        return Err(format!("token decimals {n} on {chain}: at most 36"));
    }
    for (i, tag) in own.tags.iter().enumerate() {
        if !TOKEN_TAGS.contains(&tag.as_str()) || own.tags[..i].contains(tag) {
            return Err(format!(
                "token tag {tag:?} is repeated or not one of {}",
                TOKEN_TAGS.join(", ")
            ));
        }
    }
    // A liability records units owed. It cannot also carry asset pricing or policy tags.
    if own.tags.iter().any(|tag| tag == "debt")
        && (own.tags.len() != 1
            || own.underlying.is_none()
            || own.price.is_some()
            || own.alias.is_some()
            || address.values().any(|a| a == NATIVE))
    {
        return Err("token debt: declare an underlying and no price, alias or other tags".into());
    }
    if let Some(underlying) = own.underlying.as_ref().filter(|u| !u.contains('/')) {
        let entry = (contracts.get(underlying))
            .filter(|entry| underlying != label && entry.token.is_some())
            .ok_or_else(|| format!("token underlying {underlying} is not another token"))?;
        if !entry.address.keys().any(|c| address.contains_key(c)) {
            return Err(format!(
                "token underlying {underlying} shares no chain with it"
            ));
        }
    }
    let native = address.values().any(|a| a == NATIVE);
    if native && own.icon.is_none() {
        return Err("token: a native coin needs an icon".into());
    }
    if native && (own.price.as_ref()).is_some_and(|p| p.get("market").is_none()) {
        return Err("token price: a native coin is priced by { market: id }, or not at all".into());
    }
    if let Some(alias) = &own.alias {
        let entry = (contracts.get(alias))
            .filter(|_| native)
            .ok_or("token alias: only a native coin has an alias")?;
        let own_token = matches!(entry.token, Some(TokenEntry::Own(_)));
        let covers = address
            .keys()
            .all(|chain| (entry.address.get(chain)).is_some_and(|a| a != NATIVE));
        if !own_token || !covers {
            return Err(format!(
                "token alias {alias}: not a token with an address on each of its chains"
            ));
        }
    }
    // A rate is read from the token's own contract: a view function of its ABI.
    if let Some(rate) = (own.price.as_ref())
        .and_then(|p| p.get("rate"))
        .and_then(Value::as_str)
        && !reads.iter().any(|read| self::name(read) == rate)
    {
        return Err(format!(
            "token price rate {rate}: no view function {rate} in its ABI"
        ));
    }
    Ok(TokenEntry::Own(OwnToken {
        decimals: Decimals::PerChain(decimals),
        ..own.clone()
    }))
}

impl Claim {
    /// C5: every function a rule names exists on a contract at a fixed
    /// address, with the right shape. The answer never comes from the
    /// contract being checked.
    fn check(
        &self,
        contracts: &BTreeMap<String, Contract>,
        chains: &[String],
        members: &BTreeMap<String, Vec<u8>>,
    ) -> Result<(), String> {
        let rule = self.rule()?;
        let fixed = |key: &str, label: &str| -> Result<&Contract, String> {
            let entry = contracts
                .get(label)
                .ok_or_else(|| format!("claim.{key}: {label} is not a contracts label"))?;
            if entry.address.is_empty() {
                return Err(format!(
                    "claim.{key}: {label} has no fixed address; the answer must come from a contract at a fixed address"
                ));
            }
            Ok(entry)
        };
        let abi = |label: &str, entry: &Contract| -> Result<JsonAbi, String> {
            let path = entry.interface(label).unwrap_or_default();
            let bytes = members
                .get(&path)
                .ok_or_else(|| format!("{path} is not in the bundle"))?;
            serde_json::from_slice(bytes).map_err(|e| format!("{path}: {e}"))
        };
        let function = |abi: &JsonAbi, key: &str, name: &str, inputs: &[&str], output: &str| {
            let ok = abi.functions().any(|f| {
                f.name == name
                    && f.inputs
                        .iter()
                        .map(|p| p.ty.as_str())
                        .eq(inputs.iter().copied())
                    && f.outputs.len() == 1
                    && f.outputs[0].ty == output
            });
            match ok {
                true => Ok(()),
                false => Err(format!(
                    "claim.{key}: {name} must take ({}) and return {output}",
                    inputs.join(", ")
                )),
            }
        };
        if self.confirm.is_some() && self.parent.is_none() {
            return Err("claim.confirm goes with claim.parent".into());
        }
        match rule {
            "address" => match self.address.as_ref().expect("the rule") {
                AddressRule::Function(call) => {
                    let (label, name) = call.split_once('.').ok_or_else(|| {
                        format!("claim.address: write label.function, not {call}")
                    })?;
                    let entry = fixed("address", label)?;
                    function(&abi(label, entry)?, "address", name, &[], "address[]")
                }
                AddressRule::Listed(by_chain) => {
                    for (chain, list) in by_chain {
                        let entries = list.iter().map(|a| (chain, a));
                        address_map(&format!("claim.address.{chain}"), entries, chains)?;
                    }
                    Ok(())
                }
            },
            "parent" => {
                let label = self.parent.as_deref().expect("the rule");
                let entry = fixed("parent", label)?;
                match &self.confirm {
                    Some(name) => {
                        function(&abi(label, entry)?, "confirm", name, &["address"], "bool")
                    }
                    None => Ok(()),
                }
            }
            "nft" => fixed("nft", self.nft.as_deref().expect("the rule")).map(|_| ()),
            "account" => {
                let account = self.account.as_ref().expect("the rule");
                let program = fixed("account", &account.program)?;
                if program.family() != Some(Family::Svm) {
                    return Err(format!(
                        "claim.account: {} is not a Solana program",
                        account.program
                    ));
                }
                Ok(())
            }
            _ => match self.api.as_deref() {
                Some("rust") => Ok(()),
                other => Err(format!("claim.api takes the word rust, not {other:?}")),
            },
        }
    }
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
            Self::Text(text) if text == PACKAGE => "a contract of this package".to_owned(),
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
            Self::Max(Max { max }) => match max {
                Amount::Number(n) => format!("at most {n}"),
                Amount::Text(n) => format!("at most {n}"),
            },
            Self::Within(within) => format!("within {}", within.within),
            Self::SameAs(same) => same.same_as.clone(),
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

/// The argument names in a `title`, `{asset}` as `asset`.
fn placeholders(title: &str) -> Result<Vec<&str>, String> {
    let mut names = Vec::new();
    let mut rest = title;
    while let Some(open) = rest.find('{') {
        let close = rest[open..]
            .find('}')
            .ok_or_else(|| format!("title {title:?}: a {{ is not closed"))?;
        let name = &rest[open + 1..open + close];
        if name.is_empty() || name.contains('{') {
            return Err(format!("title {title:?}: {{{name}}} names no argument"));
        }
        names.push(name);
        rest = &rest[open + close + 1..];
    }
    if rest.contains('}') {
        return Err(format!("title {title:?}: a }} has no {{"));
    }
    Ok(names)
}

/// A title's words before its first `{`, the fallback when an argument
/// cannot be shown.
fn plain(title: &str) -> &str {
    title.split('{').next().unwrap_or_default().trim()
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
                let accounts = instruction
                    .account_roles()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .enumerate()
                    .map(|(i, role)| Slot {
                        name: role.name,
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
    /// contract is; `$nonzero`, `max`, `within` and `same_as` are for EVM
    /// values; an exact value must be one of the type (of an array's items);
    /// `token_owner` is for Solana accounts; a list is any of these but
    /// `token_owner`.
    fn accepts(
        &self,
        expect: &Expect,
        address: &BTreeMap<String, String>,
        contracts: &BTreeMap<String, Contract>,
        call: &Found,
    ) -> Result<(), String> {
        let reference = |text: &str| -> Result<bool, String> {
            let Some(target) = text.strip_prefix('$') else {
                return Ok(false);
            };
            if ![ArgCheck::WALLET, PACKAGE].contains(&text) {
                let contract = contracts
                    .get(target)
                    .ok_or_else(|| format!("{text} names no [contracts] label"))?;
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
        let uint = |key: &str| match item {
            Some(DynSolType::Uint(_)) => Ok(()),
            _ => Err(format!("{key} needs an EVM uint argument")),
        };
        let literal = match expect {
            Expect::Max(Max { max }) => return max.read().and_then(|_| uint("max")),
            Expect::Within(within) => return within.seconds().and_then(|_| uint("within")),
            Expect::SameAs(SameAs { same_as }) => {
                let other = (call.slot(same_as))
                    .ok_or_else(|| format!("same_as {same_as} is not one of its arguments"))?;
                return match (&other.kind, item) {
                    (Kind::Evm(other), Some(item)) if other == item => Ok(()),
                    _ => Err(format!("same_as {same_as} is not of the same EVM type")),
                };
            }
            Expect::Any(options) => {
                if options.is_empty() {
                    return Err("an empty list allows nothing".into());
                }
                for option in options {
                    if matches!(option, Expect::TokenOwner(_) | Expect::Any(_)) {
                        return Err("a list holds values, not token_owner or lists".into());
                    }
                    self.accepts(option, address, contracts, call)?;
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
            (_, Some(ty)) => ArgCheck::form(ty, &literal)
                .map(drop)
                .map_err(|e| format!("{literal:?} is not a {ty}: {e}")),
            (Kind::Account | Kind::Svm { pubkey: true }, _) => {
                checked_address(Family::Svm, &literal).map(drop)
            }
            _ => Ok(()),
        }
    }
}

const PACKAGE: &str = "$package";

/// Whether `name` can be a Rust guard's `NAME`.
fn is_guard_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && (name.bytes()).all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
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

/// The one check for an address map (`chain → address`) anywhere in the
/// file: contract deployments, token addresses, oracle feeds, listed
/// claims. Not empty; every chain a known chain the package covers (by name
/// or family wildcard); every address valid for that chain's family. The
/// result is normalized: EVM lowercased, Solana as written.
pub(crate) fn address_map<'a>(
    key: &str,
    entries: impl IntoIterator<Item = (&'a String, &'a String)>,
    chains: &[String],
) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (chain, value) in entries {
        let family = CHAINS
            .iter()
            .find(|(name, ..)| name == chain)
            .map(|(_, family, _)| *family)
            .ok_or_else(|| format!("{key}.{chain}: {chain} is not a known chain"))?;
        let covered = chains
            .iter()
            .any(|d| d == chain || wildcard_family(d) == Some(family));
        if !covered {
            return Err(format!("{key}.{chain}: {chain} is not in package.chains"));
        }
        let address = checked_address(family, value).map_err(|e| format!("{key}.{chain}: {e}"))?;
        out.insert(chain.clone(), address);
    }
    if out.is_empty() {
        return Err(format!("{key}: no address"));
    }
    Ok(out)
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

    struct SharedToken;

    impl Catalogue for SharedToken {
        fn load(&self) -> anyhow::Result<()> {
            Ok(())
        }

        fn shared_transfer(&self, _: u64, _: &str, selector: &str) -> bool {
            selector == "a9059cbb"
        }

        fn has_row(&self, _: u64, _: &str, selector: &str) -> bool {
            selector == "095ea7b3"
        }
    }

    #[test]
    fn native_review_uses_bincode_string_lengths() {
        let contract: Contract = toml::from_str(
            r#"
            address = { solana = "11111111111111111111111111111111" }
            write = ["seed"]
        "#,
        )
        .unwrap();
        let idl = serde_json::json!({"name":"demo","version":"1","framework":"native",
            "instructions":[{"name":"seed","native_discriminator":[1],"args":[{"name":"value","type":"string"}],"accounts":[]}]});
        let descriptor = Descriptor::compile(
            &[("demo".into(), contract)].into(),
            &["solana".into()],
            &[("idl/demo.json".into(), serde_json::to_vec(&idl).unwrap())].into(),
        )
        .unwrap();
        let mut legacy = descriptor.clone();
        legacy.contracts.get_mut("demo").unwrap().instruction_format = None;
        let members = BTreeMap::new();
        for format in [Format::B1, Format::B2, Format::Listed] {
            let packed = legacy.file(&members, format);
            assert!(descriptor.written(&packed, &members));
            assert_eq!(packed, descriptor.file(&members, format));
        }
        let data = [&[1u8][..], &3u64.to_le_bytes(), b"abc"].concat();
        let review = descriptor.review_ix("demo", &[], &data, "payer").unwrap();
        assert!(review.contains("abc"), "{review}");
    }

    #[test]
    fn reviews_only_declared_instructions_and_keeps_a_failed_decode_visible() {
        let contract: Contract = toml::from_str(
            r#"
            address = { solana = "11111111111111111111111111111111" }
            write = ["short", "long"]
            check.long = { authority = "$wallet" }
        "#,
        )
        .unwrap();
        let idl = serde_json::json!({
            "name": "demo", "version": "1", "instructions": [
                {"name":"short", "discriminator":[1], "args":[]},
                {"name":"long", "discriminator":[1,2], "args":[{"name":"amount","type":"u8"}],
                 "accounts":[{"name":"group","accounts":[{"name":"authority","signer":true}]}]},
                {"name":"other", "discriminator":[3], "args":[]}
            ]
        });
        let descriptor = Descriptor::compile(
            &[("demo".into(), contract)].into(),
            &["solana".into()],
            &[("idl/demo.json".into(), serde_json::to_vec(&idl).unwrap())].into(),
        )
        .unwrap();
        let review = |data: &[u8]| descriptor.review_ix("demo", &["payer".into()], data, "payer");
        assert!(
            review(&[1, 2, 7])
                .unwrap()
                .contains("demo.long(amount: 7, authority: wallet); integers in base units")
        );
        assert!(
            review(&[1, 2])
                .unwrap()
                .contains("demo.long(authority: wallet); arguments not decoded")
        );
        assert_eq!(review(&[3]), None);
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
                let contracts = [("token".to_owned(), contract)].into();
                Descriptor::compile(&contracts, &["base".into()], &members)?.guards(
                    "local/demo",
                    &members,
                    &SharedToken,
                )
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
}
