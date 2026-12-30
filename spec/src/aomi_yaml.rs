//! `aomi.yaml`, the package manifest of contract 2 (Part C of the design):
//! eight top-level keys, facts only. [`read`] checks the file and maps it to
//! the sections the rest of the crate already validates and compiles
//! (`[package]`, `[contracts.<label>]` with each contract's calls,
//! `[network]`, `[[secrets]]`, `[limits]`, `[capabilities]`), so the same
//! file compiles to the same `descriptor.json` the 1.x `aomi.toml` did. The
//! keys only `aomi.yaml` has (`tokens`, `portfolio`, `uses`, `parts`, claim
//! rules) come back as [`Extras`].

use std::collections::BTreeMap;

use indexmap::IndexMap;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::contracts::{Approvals, Claim, Decimals, Expect, Tokens};
use crate::manifest::Skill;
use aomi_sandbox::yaml::{Node, from_node, load};

/// The file name.
pub const AOMI_YAML: &str = "aomi.yaml";

/// A package: what it is, the contracts and tokens it uses, what the agent may
/// send and what its code may reach.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AomiYaml {
    /// The package's identity, looks and skills.
    pub package: Package,
    /// A wallet this package's service manages for each person, for venues that
    /// need their own key.
    #[serde(default)]
    pub wallet: Option<aomi_sandbox::WalletPolicy>,
    /// The part of another package that reads this one's contracts:
    /// `publisher/package:part@range`. The contracts here need a `claim`.
    #[serde(default)]
    pub uses: Option<String>,
    /// Named versions of a protocol, each with its own contracts, tokens, calls
    /// and skill. Labels stay unique across parts.
    #[serde(default)]
    pub parts: IndexMap<String, Part>,
    /// The contracts the package works with, each under a label (`[a-z0-9-]`,
    /// not `wallet` or `nonzero`) that the rest of the file uses.
    #[serde(default)]
    pub contracts: IndexMap<String, ContractYaml>,
    /// The tokens the package touches, each under a label: that of its
    /// contract, or its own with an `address`. People then see symbols and
    /// logos, not addresses.
    #[serde(default)]
    pub tokens: IndexMap<String, TokenYaml>,
    /// The functions the agent may send, by contract label, and what their
    /// arguments must be. A broken rule refuses the transaction.
    #[serde(default)]
    pub calls: IndexMap<String, Calls>,
    /// Events that tell Aomi when to read a person's positions again.
    #[serde(default)]
    pub portfolio: Option<Portfolio>,
    /// What the package's code may reach and ask for. Nothing is allowed unless
    /// listed.
    #[serde(default)]
    pub permissions: Option<Permissions>,
    /// With `imports`, read only so that a published release opens
    /// ([`Extras::typescript`]).
    #[serde(default)]
    #[schemars(skip)]
    pub modules: IndexMap<String, String>,
    #[serde(default)]
    #[schemars(skip)]
    pub imports: Vec<String>,
}

/// The package's identity, looks and skills.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Package {
    /// The package's id under your publisher, lowercase `[a-z0-9-]`, and the
    /// prefix of its tools.
    pub name: String,
    /// The name people see, 1 to 40 characters on one line.
    pub display_name: String,
    /// One sentence on what the package does, for the Library and the model.
    pub description: String,
    /// The release's semantic version, such as `1.4.0`. Each can be published
    /// once.
    pub version: String,
    /// The range of Aomi's package interface it works with, such as `^2.0`.
    pub engine: String,
    /// Chain names or family wildcards (`evm:*`, `svm:*`) it works on. Left
    /// out, the chains of its contract addresses.
    #[serde(default)]
    #[schemars(schema_with = "crate::vocabulary::chains_schema")]
    pub chains: Option<Vec<String>>,
    /// Path of the package's logo: a square, single-color `.svg` of at most 32
    /// KB, drawn in `currentColor`.
    #[serde(default)]
    pub icon: Option<String>,
    /// What the package is for, each once: `lending`, `dex`, `bridge`,
    /// `staking`, `perps`, `prediction`, `payments`, `yield`, `rwa`, `nft`,
    /// `data`, `social` or `wallet`.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Instructions the model loads when they fit the request.
    #[serde(default)]
    pub skills: Vec<Skill>,
    /// Path of a `guards.json` with checks that `calls` cannot express. Most
    /// packages need none.
    #[serde(default)]
    pub guards: Option<String>,
}

/// One version of a protocol inside a package.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Part {
    /// The version's name, which also tells the model when to load its skill.
    /// Not empty.
    pub name: String,
    /// Path of the `.md` skill for this version.
    #[serde(default)]
    pub skill: Option<String>,
    /// This version's contracts, as in the top-level `contracts`. At least one.
    #[serde(default)]
    pub contracts: IndexMap<String, ContractYaml>,
    /// This version's tokens, as in the top-level `tokens`.
    #[serde(default)]
    pub tokens: IndexMap<String, TokenYaml>,
    /// What the agent may send on this version's contracts, as in the top-level
    /// `calls`.
    #[serde(default)]
    pub calls: IndexMap<String, Calls>,
    /// The events to watch on this version's contracts.
    #[serde(default)]
    pub portfolio: Option<Portfolio>,
}

/// A contract or program: `addresses`, or a `claim` rule that finds it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContractYaml {
    /// The name people see, such as `Aave pool`. Without one, a package with
    /// several contracts shows their addresses.
    #[serde(default)]
    pub name: Option<String>,
    /// Path of its ABI, for an EVM contract. `abi/<label>.json` when left out.
    #[serde(default)]
    pub abi: Option<String>,
    /// Path of its IDL, for a Solana program. `idl/<label>.json` when left out.
    #[serde(default)]
    pub idl: Option<String>,
    /// Its address on each chain, by chain name, always in quotes. `native` on
    /// every chain makes it the chain's own coin.
    #[serde(default)]
    pub addresses: Option<IndexMap<String, String>>,
    /// The rule that finds the contract, when it has no fixed address.
    /// Positions are read from it; `calls` need fixed `addresses`.
    #[serde(default)]
    pub claim: Option<Claim>,
    /// The package whose reader reads this claimed contract:
    /// `publisher/package@range`.
    #[serde(default)]
    pub uses: Option<String>,
    /// Path of its own `.svg` logo, held to the package icon's rules. The
    /// package's logo when left out.
    #[serde(default)]
    pub icon: Option<String>,
}

/// A token: a reference to a listed one (`aomi/tokens:USDC`) or a definition.
#[derive(Debug, JsonSchema)]
#[schemars(untagged)]
pub enum TokenYaml {
    Reference(String),
    Definition(Box<TokenDefinition>),
}

/// A word, or a map read with its own key errors.
macro_rules! word_or_map {
    ($ty:ident, $word:ident, $map:ident, $expect:literal) => {
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
                struct V;
                impl<'de> serde::de::Visitor<'de> for V {
                    type Value = $ty;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str($expect)
                    }
                    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<$ty, E> {
                        Ok($ty::$word(v.to_owned()))
                    }
                    fn visit_map<A: serde::de::MapAccess<'de>>(
                        self,
                        map: A,
                    ) -> Result<$ty, A::Error> {
                        Deserialize::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                            .map($ty::$map)
                    }
                }
                de.deserialize_any(V)
            }
        }
    };
}

word_or_map!(
    TokenYaml,
    Reference,
    Definition,
    "a reference such as aomi/tokens:USDC, or a definition"
);

/// A token your protocol issues, exactly as it is on chain.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenDefinition {
    /// Its address on each chain, by chain name. Left out, those of the
    /// contract with the same label.
    #[serde(default)]
    pub address: Option<IndexMap<String, String>>,
    /// The ticker people see, exactly as on chain: 1 to 16 ASCII letters,
    /// digits or `. _ + $ -`.
    #[schemars(required)]
    pub symbol: Option<String>,
    /// The token's full name, exactly as on chain: 1 to 40 characters on one
    /// line.
    #[schemars(required)]
    pub name: Option<String>,
    /// Its decimals, one number or one per chain, at most 36. Compared with the
    /// chain before the release is approved.
    #[schemars(required)]
    pub decimals: Option<Decimals>,
    /// The token it stands for, by label or reference, when it is a wrapper,
    /// receipt, vault share or debt. People see that token's logo with yours in
    /// the corner.
    #[serde(default)]
    pub underlying: Option<String>,
    /// How it is priced: `market`, or one of `market`, `rate` and `oracle` with
    /// a value. The market price when left out.
    #[serde(default)]
    pub price: Option<Price>,
    /// Path of its `.svg` logo, held to the package icon's rules.
    #[serde(default)]
    pub icon: Option<String>,
    /// What kind of token it is, each once: `usd-stable`, `policy`, `wrapped`,
    /// `bridged` or `debt`. `debt` stands alone and needs `underlying`; the
    /// others count only in Aomi's own token list.
    #[serde(default)]
    pub tags: Vec<String>,
    /// For a chain's native coin only: the label of the token whose addresses
    /// hold the same balance, such as Arc's USDC.
    #[serde(default)]
    pub alias: Option<String>,
}

/// `market`, `{ market: id }`, `{ rate: function }` or
/// `{ oracle: { chain: feed } }`.
#[derive(Debug, JsonSchema)]
#[schemars(untagged)]
pub enum Price {
    Word(String),
    Method(PriceMethod),
}

/// Exactly one way to price a token.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PriceMethod {
    /// The market price under this id, such as `coingecko:ethereum`.
    #[serde(default)]
    pub market: Option<String>,
    /// A view function of the token's own ABI that returns how much
    /// `underlying` one token is worth. Needs `underlying`.
    #[serde(default)]
    pub rate: Option<String>,
    /// The address of its price feed on each chain, by chain name.
    #[serde(default)]
    pub oracle: Option<IndexMap<String, String>>,
}

/// The functions the agent may send on one contract, each with its rule:
/// written out in `functions`, or taken whole from another label by `same_as`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("oneOf" = [
    { "required": ["functions"], "not": { "required": ["same_as"] } },
    { "required": ["same_as"], "maxProperties": 1 },
]))]
pub struct Calls {
    /// Another label under `calls` whose rules this contract has too, all of
    /// them. Written alone.
    #[serde(default)]
    pub same_as: Option<String>,
    /// The functions the agent may send, each with what its arguments must be.
    /// `{}` allows any arguments. An overloaded function is written with its
    /// types.
    #[serde(default)]
    pub functions: Option<IndexMap<String, IndexMap<String, Expect>>>,
    /// Arguments that only raise a warning when they differ, by function. EVM
    /// only.
    #[serde(default)]
    pub warn: IndexMap<String, IndexMap<String, Expect>>,
    /// What this contract may be approved to spend: `true` for any ERC-20 Aomi
    /// knows, a list of token labels, or labels by standard. EVM only.
    #[serde(default)]
    pub spender: Option<Spender>,
    /// The functions that may carry the chain's native coin. Each must be
    /// payable in the ABI.
    #[serde(default)]
    pub payable: Vec<String>,
    /// The id of one of Aomi's built-in guards, for checks that arguments alone
    /// cannot make.
    #[serde(default)]
    pub guard: Option<String>,
    /// A few words for a function, at most 48 characters, such as
    /// `Supply {asset}`, where `{asset}` names an address argument. Kept with
    /// the release; the agent words the titles people see in chat.
    #[serde(default)]
    pub titles: IndexMap<String, String>,
}

impl Calls {
    /// The rules `label` has in `all`: its own, or those of the label its
    /// `same_as` names, which must be written out there.
    fn of<'a>(all: &'a IndexMap<String, Self>, label: &str) -> Result<&'a Self, String> {
        let own = &all[label];
        let Some(other) = &own.same_as else {
            return match own.functions {
                Some(_) => Ok(own),
                None => Err(format!(
                    "calls.{label}: write functions, or same_as: <another label under calls>"
                )),
            };
        };
        let alone = own.functions.is_none()
            && own.warn.is_empty()
            && own.spender.is_none()
            && own.payable.is_empty()
            && own.guard.is_none()
            && own.titles.is_empty();
        if !alone {
            return Err(format!(
                "calls.{label}: same_as stands alone; remove the other keys, or write the rules out"
            ));
        }
        match all.get(other) {
            None => Err(format!(
                "calls.{label}.same_as: {other} is not a label under calls"
            )),
            Some(target) if target.same_as.is_some() => Err(format!(
                "calls.{label}.same_as: {other} is itself same_as; name the label that has the rules"
            )),
            Some(_) => Self::of(all, other),
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Spender {
    Any(bool),
    Erc20(Vec<String>),
    ByStandard(Tokens),
}

/// When to read a person's positions again.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Portfolio {
    /// By contract label and event name, which argument of the event says whose
    /// position changed.
    #[serde(default)]
    pub watch: IndexMap<String, IndexMap<String, Watch>>,
}

/// Exactly one of `position`, `holder` and `range`, each an argument of the
/// event.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    /// The argument that holds the position's id, such as `tokenId`.
    #[serde(default)]
    pub position: Option<String>,
    /// The argument that holds the wallet whose position changed.
    #[serde(default)]
    pub holder: Option<String>,
    /// The two arguments that hold the lower and upper end of the price range
    /// that changed.
    #[serde(default)]
    pub range: Option<[String; 2]>,
}

/// What a package's code may reach and ask for.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Permissions {
    /// The hosts its code may call over HTTPS, by exact name. Write `{ host,
    /// rate, ... }` to slow requests to one down.
    #[serde(default)]
    pub http: Vec<Host>,
    /// The keys its requests need. Aomi adds each to requests to its `hosts`;
    /// the code sees the value only with `reveal`.
    #[serde(default)]
    #[schemars(with = "Vec<aomi_sandbox::SecretSlot>")]
    pub secrets: Vec<Value>,
    /// Higher limits for each tool call. A value above its maximum is refused.
    #[serde(default)]
    #[schemars(with = "Option<aomi_sandbox::LimitsConfig>")]
    pub limits: Option<Value>,
    /// The exact HTTP requests each position reader may send, by reader name.
    /// With at least one entry, a reader left out sends none, like one with
    /// `[]`; an empty map limits nothing. Agents' own code can run readers only
    /// with it.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, Vec<aomi_sandbox::HttpGrant>>")]
    pub readers: Option<Value>,
    /// The kinds of transaction its tools may prepare: `evm`, `svm`.
    #[serde(default)]
    pub transactions: Vec<String>,
    /// The messages its tools may ask a person to sign. Any other is refused.
    #[serde(default)]
    #[schemars(with = "Vec<aomi_sandbox::SignatureCapability>")]
    pub signatures: Vec<Value>,
}

#[derive(Debug, JsonSchema)]
#[schemars(untagged)]
pub enum Host {
    Name(String),
    Paced(PacedHost),
}

word_or_map!(
    Price,
    Word,
    Method,
    "market, or { market }, { rate } or { oracle }"
);
word_or_map!(Host, Name, Paced, "a host name, or { host, rate, ... }");

/// A host with a limit on how fast it is called.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PacedHost {
    /// The exact host name.
    pub host: String,
    /// How many requests per time, `<n>/<duration>`, such as `4/1400ms`. Shared
    /// by every call of the package.
    pub rate: String,
    /// How many requests may go at once. The number in `rate` when left out.
    #[serde(default)]
    pub burst: Option<u32>,
    /// What a request costs, by the start of its path. 1 when none matches.
    #[serde(default)]
    pub weights: IndexMap<String, u32>,
    /// How long a request waits its turn before it fails, such as `2s`. 4
    /// seconds when left out, at most 10.
    #[serde(default)]
    pub max_wait: Option<String>,
    /// The name of a secret that lifts the limit when it has a value, such as a
    /// paid key.
    #[serde(default)]
    pub skip_with: Option<String>,
}

/// What only `aomi.yaml` says, kept beside the compiled sections.
#[derive(Clone, Debug, Default)]
pub struct Extras {
    /// Contract labels grouped by the part which reads them.
    pub parts: IndexMap<String, Vec<String>>,
    /// Contract label to the external reader requested at publish.
    pub uses: IndexMap<String, String>,
    /// Token label → reference or definition (as JSON).
    pub tokens: IndexMap<String, Value>,
    /// Contract label → event → what it points at.
    pub watch: IndexMap<String, IndexMap<String, Watch>>,
    /// The `modules` (name to file) and `imports` (package to range) of a
    /// release published with TypeScript, as its stored manifest has them.
    /// Nothing uses them, and packing refuses them.
    pub typescript: Map<String, Value>,
}

/// Keys a 1.x author reaches for, and where they went.
const MOVED: [(&str, &str); 17] = [
    ("onchain", "contracts"),
    ("address", "addresses (or claim.address)"),
    ("confirmed_by", "claim.confirm"),
    ("confirm", "claim.confirm"),
    ("write", "calls.<label>.functions"),
    ("check", "calls.<label>.functions"),
    ("approval_spender", "calls.<label>.spender"),
    ("native_value", "calls.<label>.payable"),
    ("verify", "calls.<label>.guard"),
    ("interface", "abi (or idl)"),
    ("network", "permissions.http"),
    ("hosts", "permissions.http"),
    ("secrets", "permissions.secrets"),
    ("limits", "permissions.limits"),
    (
        "capabilities",
        "permissions.transactions and permissions.signatures",
    ),
    ("tools", "the Tool trait (WRITES, ICON)"),
    ("token", "tokens.<label>"),
];

/// One line with a hint for an unknown key.
fn hinted(message: String) -> String {
    let Some(rest) = message.split("unknown field `").nth(1) else {
        return message;
    };
    let key = rest.split('`').next().unwrap_or_default();
    let at = message.split(": unknown field").next().unwrap_or_default();
    // The path names the unknown key itself; the hint names the parent.
    let path = at.strip_suffix(&format!(".{key}")).unwrap_or(at);
    if let Some((_, to)) = MOVED.iter().find(|(from, _)| *from == key) {
        return format!("{path}.{key}: unknown key; did you mean {to}?");
    }
    let expected: Vec<&str> = rest
        .split("expected ")
        .nth(1)
        .unwrap_or_default()
        .split('`')
        .skip(1)
        .step_by(2)
        .collect();
    match expected.iter().min_by_key(|k| distance(k, key)) {
        Some(near) if distance(near, key) <= 3 => {
            format!("{path}.{key}: unknown key; did you mean {near}?")
        }
        _ => format!("{path}.{key}: unknown key"),
    }
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// Reads `aomi.yaml`: the 1.x-shaped sections the validators take (as one
/// JSON value with `package`, `contracts`, `network`, `secrets`, `limits`,
/// `capabilities`) and the extras. Refuses what Part C's checks refuse that
/// needs no interface file; the rest runs when the descriptor compiles.
pub fn read(text: &str) -> Result<(Value, Extras), String> {
    let node = load(text)?;
    let root = match &node {
        Node::Map(entries) => entries,
        _ => return Err("aomi.yaml must be a map of sections".into()),
    };
    match crate::manifest::kind(&node)? {
        crate::manifest::Kind::Package => {}
        crate::manifest::Kind::Project => {
            return Err("this is a project root (project:), not a package file (package:)".into());
        }
    }
    if let Some((key, _)) = root.iter().find(|(k, _)| k == "onchain") {
        return Err(format!("{key}: unknown key; did you mean contracts?"));
    }
    let file: AomiYaml = from_node(&node).map_err(hinted)?;
    let permissions = node
        .get("permissions")
        .map(Node::json)
        .unwrap_or(Value::Null);
    compile(file, permissions)
}

/// Compile parts in the same namespace as the package. Duplicate labels
/// would otherwise silently replace a contract, a guard or a watched event.
fn merge<T>(
    target: &mut IndexMap<String, T>,
    entries: IndexMap<String, T>,
    part: &str,
    section: &str,
) -> Result<(), String> {
    for (label, value) in entries {
        if target.contains_key(&label) {
            return Err(format!("parts.{part}.{section}.{label}: duplicate label"));
        }
        target.insert(label, value);
    }
    Ok(())
}

fn compile(mut file: AomiYaml, permissions_json: Value) -> Result<(Value, Extras), String> {
    let mut extras = Extras::default();
    if !file.modules.is_empty() {
        let modules = json!(file.modules);
        extras.typescript.insert("modules".into(), modules);
    }
    if !file.imports.is_empty() {
        let imports: Map<String, Value> = (file.imports.iter())
            .map(|text| text.split_once('@').unwrap_or((text, "")))
            .map(|(package, range)| (package.to_owned(), json!(range)))
            .collect();
        extras.typescript.insert("imports".into(), json!(imports));
    }
    if let Some(uses) = &file.uses {
        reader_reference(uses, true).map_err(|e| format!("uses: {e}"))?;
        if !file.contracts.values().any(|c| c.claim.is_some()) {
            return Err("uses: declare the local deployments with a claim".into());
        }
        for contract in file.contracts.values_mut().filter(|c| c.claim.is_some()) {
            if contract.uses.is_some() {
                return Err("uses: cannot shadow a contract's reader".into());
            }
            contract.uses = Some(uses.clone());
        }
    }
    for (key, part) in file.parts {
        if !crate::is_name(&key) || part.name.trim().is_empty() || part.contracts.is_empty() {
            return Err(format!("parts.{key}: expected a named group of contracts"));
        }
        if let Some(path) = part.skill {
            file.package.skills.push(Skill {
                id: key.clone(),
                path,
                description: part.name,
            });
        }
        extras
            .parts
            .insert(key.clone(), part.contracts.keys().cloned().collect());
        merge(&mut file.contracts, part.contracts, &key, "contracts")?;
        merge(&mut file.tokens, part.tokens, &key, "tokens")?;
        merge(&mut file.calls, part.calls, &key, "calls")?;
        if let Some(portfolio) = part.portfolio {
            let root = file.portfolio.get_or_insert_with(|| Portfolio {
                watch: IndexMap::new(),
            });
            merge(&mut root.watch, portfolio.watch, &key, "portfolio.watch")?;
        }
    }
    let p = &file.package;
    let mut package = json!({
        "name": p.name,
        "display_name": p.display_name,
        "description": p.description,
        "version": p.version,
        "engine": p.engine,
    });
    let set = |package: &mut Value, key: &str, value: Value| {
        package[key] = value;
    };
    if let Some(chains) = &p.chains {
        set(&mut package, "chains", json!(chains));
    }
    if let Some(icon) = &p.icon {
        set(&mut package, "icon", json!(icon));
    }
    if !p.tags.is_empty() {
        set(&mut package, "tags", json!(p.tags));
    }
    if !p.skills.is_empty() {
        set(&mut package, "skills", json!(p.skills));
    }
    if let Some(guards) = &p.guards {
        set(&mut package, "guards", json!(guards));
    }

    let mut contracts = Map::new();
    for (label, c) in &file.contracts {
        let at = |e: String| format!("contracts.{label}.{e}");
        let mut entry = Map::new();
        match (&c.addresses, &c.claim) {
            (Some(_), Some(_)) => {
                return Err(at(
                    "claim: has both addresses and a claim rule; pick one".into()
                ));
            }
            (None, None) => {
                return Err(format!(
                    "contracts.{label}: give addresses, or a claim rule (address, parent, nft, account, api)"
                ));
            }
            (Some(addresses), None) => {
                entry.insert("address".into(), json!(addresses));
            }
            (None, Some(claim)) => {
                claim.rule().map_err(at)?;
                entry.insert(
                    "claim".into(),
                    serde_json::to_value(claim).unwrap_or_default(),
                );
            }
        }
        let path = match (&c.abi, &c.idl) {
            (Some(_), Some(_)) => return Err(at("idl: write abi or idl, not both".into())),
            (Some(path), None) | (None, Some(path)) => Some(path.clone()),
            (None, None) => None,
        };
        if let Some(path) = path {
            entry.insert("interface".into(), json!(path));
        }
        if let Some(name) = &c.name {
            entry.insert("name".into(), json!(name));
        }
        if let Some(icon) = &c.icon {
            entry.insert("icon".into(), json!(icon));
        }
        if let Some(uses) = &c.uses {
            reader_reference(uses, false).map_err(|e| at(format!("uses: {e}")))?;
            if c.claim.is_none() {
                return Err(at("uses: an imported reader needs a claim".into()));
            }
            extras.uses.insert(label.clone(), uses.clone());
        }
        contracts.insert(label.clone(), Value::Object(entry));
    }

    for label in file.calls.keys() {
        let at = |e: String| format!("calls.{label}.{e}");
        let entry = contracts
            .get_mut(label)
            .and_then(Value::as_object_mut)
            .ok_or_else(|| format!("calls.{label}: {label} is not a contracts label"))?;
        let family = family_of(entry, &file.contracts[label]);
        let calls = Calls::of(&file.calls, label)?;
        let functions = calls.functions.iter().flatten();
        let names: Vec<&String> = functions.clone().map(|(name, _)| name).collect();
        entry.insert("write".into(), json!(names));
        let checks: Map<String, Value> = functions
            .filter(|(_, rule)| !rule.is_empty())
            .map(|(name, rule)| (name.clone(), json!(rule)))
            .collect();
        if !checks.is_empty() {
            entry.insert("check".into(), Value::Object(checks));
        }
        if !calls.warn.is_empty() {
            entry.insert("warn".into(), json!(calls.warn));
        }
        if !calls.titles.is_empty() {
            entry.insert("title".into(), json!(calls.titles));
        }
        if !calls.payable.is_empty() {
            entry.insert("native_value".into(), json!(calls.payable));
        }
        if let Some(spender) = &calls.spender {
            let approvals = match spender {
                Spender::Any(any) => Approvals::Known(*any),
                Spender::Erc20(labels) => Approvals::Tokens(Tokens {
                    erc20: labels.clone(),
                    ..Default::default()
                }),
                Spender::ByStandard(tokens) => Approvals::Tokens(tokens.clone()),
            };
            entry.insert(
                "approval_spender".into(),
                serde_json::to_value(approvals).unwrap_or_default(),
            );
        }
        if let Some(guard) = &calls.guard {
            if guard.contains('/') {
                return Err(at(format!(
                    "guard: write the builtin id alone, not {guard}"
                )));
            }
            entry.insert("verify".into(), json!(format!("builtin/{family}/{guard}")));
        }
    }

    // A token's facts go on the contract entry of its label (one made for a
    // token-only label), so the descriptor, and with it the envelope the
    // release is approved by, carries them. Its addresses are its own or,
    // when it gives none, the contract's of the same label.
    for (label, token) in &file.tokens {
        let at = |e: &str| format!("tokens.{label}: {e}");
        let contract_address = (contracts.get(label))
            .and_then(|c| c.get("address"))
            .cloned();
        let value = match token {
            TokenYaml::Reference(text) => {
                let bare = !text.contains(':');
                reference(text, false).map_err(|e| at(&e))?;
                if bare {
                    if contract_address.is_none() {
                        return Err(at(&format!(
                            "{text} names no token; write {text}:<name>, or give the contract {label} an address"
                        )));
                    }
                    contracts[label]["token"] = json!(text);
                }
                json!(text)
            }
            TokenYaml::Definition(d) => {
                let address = match (&d.address, &contract_address) {
                    (None, None) => {
                        return Err(at("address is required, or refer to a listed token"));
                    }
                    (Some(own), Some(theirs)) if json!(own) != *theirs => {
                        return Err(at(&format!(
                            "address differs from contracts.{label}.addresses; write it once"
                        )));
                    }
                    (Some(own), _) => json!(own),
                    (None, Some(theirs)) => theirs.clone(),
                };
                if let Some(price) = &d.price {
                    match price {
                        Price::Word(word) if word == "market" => {}
                        Price::Word(word) => {
                            return Err(at(&format!(
                                "price: {word} is not a method; write market, rate or oracle"
                            )));
                        }
                        Price::Method(m) => {
                            let set = [m.market.is_some(), m.rate.is_some(), m.oracle.is_some()];
                            if set.iter().filter(|s| **s).count() != 1 {
                                return Err(at("price: exactly one of market, rate, oracle"));
                            }
                            if m.rate.is_some() && d.underlying.is_none() {
                                return Err(at("price: rate needs underlying"));
                            }
                        }
                    }
                }
                let (Some(symbol), Some(name), Some(decimals)) = (&d.symbol, &d.name, &d.decimals)
                else {
                    return Err(at("a defined token needs symbol, name and decimals"));
                };
                let json = TokenJson::from(&**d);
                let own = crate::contracts::OwnToken {
                    symbol: symbol.clone(),
                    name: name.clone(),
                    decimals: decimals.clone(),
                    icon: d.icon.clone(),
                    underlying: d.underlying.clone(),
                    tags: d.tags.clone(),
                    price: json.price.clone(),
                    alias: d.alias.clone(),
                };
                let entry = contracts
                    .entry(label.clone())
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .expect("an entry");
                if entry.contains_key("claim") {
                    return Err(at(&format!(
                        "contracts.{label} is found by a claim rule; a token needs fixed addresses"
                    )));
                }
                entry.insert("address".into(), address.clone());
                entry.insert("token".into(), json!(own));
                let mut v = serde_json::to_value(json).unwrap_or_default();
                v["decimals"] = json!(decimals);
                if let Some(address) = &d.address {
                    v["address"] = json!(address);
                }
                v
            }
        };
        extras.tokens.insert(label.clone(), value);
    }

    if let Some(portfolio) = &file.portfolio {
        for (label, events) in &portfolio.watch {
            if !contracts.contains_key(label) {
                return Err(format!(
                    "portfolio.watch.{label}: {label} is not a contracts label"
                ));
            }
            for (event, watch) in events {
                let set = [
                    watch.position.is_some(),
                    watch.holder.is_some(),
                    watch.range.is_some(),
                ];
                if set.iter().filter(|s| **s).count() != 1 {
                    return Err(format!(
                        "portfolio.watch.{label}.{event}: exactly one of position, holder, range"
                    ));
                }
            }
        }
        extras.watch = portfolio.watch.clone();
    }

    // A discover export can enumerate markets from on-chain data alone.
    // The sandbox still gates every HTTP request on a declared host.
    let mut root = Map::new();
    root.insert("package".into(), package);
    if !contracts.is_empty() {
        root.insert("contracts".into(), Value::Object(contracts));
    }
    if let Some(policy) = &file.wallet {
        root.insert("wallet".into(), json!(policy));
    }
    root.extend(aomi_sandbox::permission_sections(&permissions_json));
    Ok((Value::Object(root), extras))
}

/// A token definition as the release row keeps it.
#[derive(serde::Serialize)]
struct TokenJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    underlying: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    price: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alias: Option<String>,
}

impl From<&TokenDefinition> for TokenJson {
    fn from(d: &TokenDefinition) -> Self {
        Self {
            symbol: d.symbol.clone(),
            name: d.name.clone(),
            underlying: d.underlying.clone(),
            price: d.price.as_ref().map(|p| match p {
                Price::Word(w) => json!(w),
                Price::Method(m) => match (&m.market, &m.rate, &m.oracle) {
                    (Some(market), ..) => json!({ "market": market }),
                    (_, Some(rate), _) => json!({ "rate": rate }),
                    (.., oracle) => json!({ "oracle": oracle }),
                },
            }),
            icon: d.icon.clone(),
            tags: d.tags.clone(),
            alias: d.alias.clone(),
        }
    }
}

/// `evm` or `svm` for a contract's calls: its first address's chain, else
/// its interface key.
fn family_of(entry: &Map<String, Value>, c: &ContractYaml) -> &'static str {
    if let Some(chain) = (entry.get("address"))
        .and_then(Value::as_object)
        .and_then(|a| a.keys().next())
        && let Some((_, family, _)) = crate::vocabulary::CHAINS.iter().find(|(n, ..)| n == chain)
    {
        return crate::vocabulary::word(*family);
    }
    match c.idl.is_some() || c.claim.as_ref().is_some_and(|c| c.account.is_some()) {
        true => "svm",
        false => "evm",
    }
}

/// A reusable reader must select a package version, and optionally a part.
pub fn reader_reference(
    text: &str,
    require_part: bool,
) -> Result<(&str, Option<&str>, &str), String> {
    reference(text, require_part)?;
    let (body, range) = text
        .split_once('@')
        .ok_or_else(|| format!("{text} needs a version range"))?;
    let (package, part) = body
        .split_once(':')
        .map_or((body, None), |(p, n)| (p, Some(n)));
    if part.is_some_and(|p| !crate::is_name(p)) {
        return Err(format!("invalid reader part in {text}"));
    }
    Ok((package, part, range))
}

/// `publisher/package[:name][@range]`; `bare` allows no `:name`.
fn reference(text: &str, part: bool) -> Result<(), String> {
    let (body, range) = match text.split_once('@') {
        Some((body, range)) => (body, Some(range)),
        None => (text, None),
    };
    if let Some(range) = range {
        semver::VersionReq::parse(range).map_err(|e| format!("{range}: {e}"))?;
    }
    let (package, name) = match body.split_once(':') {
        Some((package, name)) => (package, Some(name)),
        None => (body, None),
    };
    let ok = package
        .split_once('/')
        .is_some_and(|(p, n)| crate::is_name(p) && crate::is_name(n));
    if !ok {
        return Err(format!("{text} is not publisher/package[:name][@range]"));
    }
    if part && name.is_none() {
        return Err(format!("{text} names no part; write {body}:<part>"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "package:\n  name: example\n  display_name: Example\n  description: An example.\n  version: 1.0.0\n  engine: ^2.0\n";

    fn yaml(rest: &str) -> Result<(Value, Extras), String> {
        read(&format!("{HEAD}{rest}"))
    }

    #[test]
    fn unknown_keys_name_where_they_went() {
        let e = yaml("contracts:\n  vault:\n    abi: abi/vault.json\n    confirmed_by: isMetaMorpho\n    claim: { parent: factory }\n").unwrap_err();
        assert_eq!(
            e,
            "contracts.vault.confirmed_by: unknown key; did you mean claim.confirm?"
        );
        let e = yaml("contracts:\n  pool:\n    adresses: { base: \"0x0000000000000000000000000000000000000001\" }\n").unwrap_err();
        assert_eq!(
            e,
            "contracts.pool.adresses: unknown key; did you mean addresses?"
        );
        let e = yaml("onchain: {}\n").unwrap_err();
        assert!(e.contains("did you mean contracts"), "{e}");
    }

    #[test]
    fn addresses_are_quoted_strings() {
        let e = yaml("contracts:\n  pool:\n    addresses: { base: 0xA238Dd80C259a72e81d7e4664a9801593F98d1c5 }\n").unwrap_err();
        assert!(e.contains("write \"0xA238"), "{e}");
    }

    #[test]
    fn contracts_need_addresses_or_one_claim_rule() {
        let e = yaml("contracts:\n  pair: { abi: abi/pair.json }\n").unwrap_err();
        assert!(e.contains("give addresses, or a claim rule"), "{e}");
        let e = yaml("contracts:\n  pair:\n    claim: { parent: factory, nft: positions }\n")
            .unwrap_err();
        assert!(
            e.contains("pick one of address, parent, nft, account, api"),
            "{e}"
        );
        let ok = yaml("contracts:\n  factory: { addresses: { base: \"0x0000000000000000000000000000000000000001\" } }\n  pair:\n    abi: abi/pair.json\n    claim: { parent: factory }\n").unwrap();
        assert_eq!(
            ok.0["contracts"]["pair"]["claim"],
            json!({ "parent": "factory" })
        );
        assert!(ok.0["contracts"]["pair"].get("address").is_none());
    }

    #[test]
    fn tokens_follow_the_price_and_address_rules() {
        let e = yaml("tokens:\n  mine: { symbol: MINE }\n").unwrap_err();
        assert!(e.contains("tokens.mine: address is required"), "{e}");
        let e = yaml("tokens:\n  w: { address: { base: \"0x0000000000000000000000000000000000000001\" }, symbol: W }\n").unwrap_err();
        assert!(e.contains("needs symbol, name and decimals"), "{e}");
        let e = yaml("tokens:\n  w: { address: { base: \"0x0000000000000000000000000000000000000001\" }, price: { rate: rate } }\n").unwrap_err();
        assert!(e.contains("rate needs underlying"), "{e}");
        let e = yaml("tokens:\n  w: { address: { base: \"0x0000000000000000000000000000000000000001\" }, price: { rate: r, oracle: { base: \"0x0000000000000000000000000000000000000002\" } }, underlying: x }\n").unwrap_err();
        assert!(e.contains("exactly one of market, rate, oracle"), "{e}");
        let ok = yaml("tokens:\n  usdc: aomi/tokens:usdc\n").unwrap();
        assert_eq!(ok.1.tokens["usdc"], json!("aomi/tokens:usdc"));
    }

    #[test]
    fn calls_map_to_the_contract_rows() {
        let (v, _) = yaml("contracts:\n  pool: { abi: abi/pool.json, addresses: { base: \"0x0000000000000000000000000000000000000001\" } }\ncalls:\n  pool:\n    spender: true\n    payable: [repayETH]\n    functions:\n      supply: { onBehalfOf: $wallet }\n      repayETH: {}\n      borrow: { interestRateMode: [1, 2] }\n").unwrap();
        let pool = &v["contracts"]["pool"];
        assert_eq!(pool["write"], json!(["supply", "repayETH", "borrow"]));
        assert_eq!(pool["check"]["supply"], json!({ "onBehalfOf": "$wallet" }));
        assert!(pool["check"].get("repayETH").is_none());
        assert_eq!(pool["native_value"], json!(["repayETH"]));
        assert_eq!(pool["approval_spender"], json!(true));
        let e = yaml("calls:\n  nope: { functions: {} }\n").unwrap_err();
        assert!(
            e.contains("calls.nope: nope is not a contracts label"),
            "{e}"
        );
    }

    #[test]
    fn same_as_takes_another_labels_rules_whole() {
        let contract = |label: &str, n: u8| {
            format!(
                "  {label}: {{ addresses: {{ base: \"0x000000000000000000000000000000000000000{n}\" }} }}\n"
            )
        };
        let contracts = format!(
            "contracts:\n{}{}",
            contract("core", 1),
            contract("prime", 2)
        );
        let core = "calls:\n  core:\n    spender: true\n    payable: [supplyETH]\n    guard: aave\n    warn: { supply: { amount: $nonzero } }\n    titles: { supply: \"Supply {asset}\" }\n    functions: { supply: { onBehalfOf: $wallet }, supplyETH: {} }\n";
        let (v, _) = yaml(&format!("{contracts}{core}  prime: {{ same_as: core }}\n")).unwrap();
        let rows = |label: &str| {
            let mut row = v["contracts"][label].clone();
            row.as_object_mut().unwrap().remove("address");
            row
        };
        assert_eq!(rows("prime"), rows("core"));
        assert_eq!(
            rows("prime")["check"]["supply"],
            json!({ "onBehalfOf": "$wallet" })
        );

        for (prime, error) in [
            (
                "{ same_as: core, functions: {} }",
                "calls.prime: same_as stands alone",
            ),
            (
                "{ same_as: core, payable: [supplyETH] }",
                "calls.prime: same_as stands alone",
            ),
            (
                "{ same_as: pool }",
                "calls.prime.same_as: pool is not a label under calls",
            ),
            (
                "{ same_as: prime }",
                "calls.prime.same_as: prime is itself same_as",
            ),
            (
                "{ spender: true }",
                "calls.prime: write functions, or same_as",
            ),
        ] {
            let e = yaml(&format!("{contracts}{core}  prime: {prime}\n")).unwrap_err();
            assert!(e.starts_with(error), "{e}");
        }
    }

    #[test]
    fn discovery_can_run_without_http() {
        assert!(yaml("contracts:\n  market:\n    claim: { api: rust }\n").is_ok());
        assert!(yaml("contracts:\n  market:\n    claim: { api: rust }\npermissions:\n  http: [blue-api.morpho.org]\n").is_ok());
    }

    #[test]
    fn uses_requires_deployments_and_a_version() {
        let e = yaml("uses: aomi/uniswap:v2@^1\n").unwrap_err();
        assert!(e.contains("local deployments"), "{e}");
        assert!(reader_reference("aomi/vault", false).is_err());
        assert!(reader_reference("aomi/vault:bad:part@^1", true).is_err());
        let e = yaml("uses: aomi/uniswap@^1\n").unwrap_err();
        assert!(e.contains("names no part"), "{e}");
        let e = yaml("parts:\n  v3: { name: Aave V3 }\n").unwrap_err();
        assert!(e.contains("parts.v3"), "{e}");
    }

    #[test]
    fn watch_takes_exactly_one_pointer() {
        let base = "contracts:\n  positions: { addresses: { ethereum: \"0x0000000000000000000000000000000000000001\" } }\nportfolio:\n  watch:\n    positions:\n";
        assert!(yaml(&format!("{base}      Collect: {{ position: tokenId }}\n")).is_ok());
        let e = yaml(&format!(
            "{base}      Collect: {{ position: tokenId, holder: owner }}\n"
        ))
        .unwrap_err();
        assert!(e.contains("exactly one of position, holder, range"), "{e}");
    }
}
