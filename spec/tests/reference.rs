//! `docs/aomi-yaml-reference.mdx`, the page builders read, written from
//! `PackageManifest::schema()`: its tables are the schema's own texts. Only
//! the order, the examples and the notes a schema cannot hold are written here.

use std::collections::BTreeSet;
use std::fmt::Write;

use aomi_spec::{PackageManifest, RootManifest};
use serde_json::{Value, json};

const PAGE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../docs/aomi-yaml-reference.mdx"
);

struct Section {
    title: &'static str,
    /// The part of an example file this section shows. Those of the package
    /// sections are one complete `aomi.yaml` together.
    example: &'static str,
    /// Schema types, each with the path its fields sit under.
    tables: &'static [(&'static str, &'static str)],
    notes: &'static str,
}

const PROJECT: &[Section] = &[
    Section {
        title: "Project",
        example: "project:\n  publisher: alice\npackages: [packages/vaults]\n",
        tables: &[("", "RootManifest"), ("project.", "Project")],
        notes: "",
    },
    Section {
        title: "Agents",
        example: "agents:\n  - name: saver\n    display_name: Saver\n    voice: agents/saver.md\n    packages: [alice/vaults]\n    defaults: [aomi/aave@^1]\n    model_cost: person\n    audience: signed-in\n    wallet_rules: { default: ask }\n",
        tables: &[
            ("", "AgentConfig"),
            ("wallet_rules.", "WalletRules"),
            ("telegram.", "Telegram"),
            ("telegram.group.", "TelegramGroup"),
            ("shortcuts[].", "Shortcut"),
        ],
        notes: "",
    },
];

const PACKAGE: &[Section] = &[
    Section {
        title: "Package",
        example: "package:\n  name: vaults\n  display_name: Alice Vaults\n  description: Deposit USDC in Alice's vaults on Base.\n  version: 0.1.0\n  engine: ^2.0\n  icon: icon.svg\n  tags: [yield]\n  skills:\n    - id: vaults\n      path: skills/vaults.md\n      description: Use when someone wants to earn on USDC.\n",
        tables: &[("", "AomiYaml"), ("package.", "Package")],
        notes: "",
    },
    Section {
        title: "Contracts",
        example: "contracts:\n  router:\n    name: Vault router\n    abi: abi/router.json\n    addresses: { base: \"0x0000000000000000000000000000000000000001\" }\n  usdc:\n    addresses: { base: \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }\n  avusdc:\n    abi: abi/share.json\n    addresses: { base: \"0x0000000000000000000000000000000000000002\" }\n  market:\n    name: Market\n    abi: abi/market.json\n    claim: { parent: router, confirm: isMarket }\n",
        tables: &[
            ("contracts.<label>.", "ContractYaml"),
            ("contracts.<label>.claim.", "Claim"),
            ("contracts.<label>.claim.account.", "AccountRule"),
        ],
        notes: "",
    },
    Section {
        title: "Tokens",
        example: "tokens:\n  usdc: aomi/tokens\n  avusdc: { symbol: avUSDC, name: Alice Vault USDC, decimals: 18, underlying: usdc }\n",
        tables: &[
            ("tokens.<label>.", "TokenDefinition"),
            ("tokens.<label>.price.", "PriceMethod"),
        ],
        notes: "For a token in Aomi's own list, write `aomi/tokens` instead of these fields. It is matched by the address of the contract with the same label. `aomi/tokens:<name>` refers to one without a contract entry.",
    },
    Section {
        title: "Calls",
        example: "calls:\n  router:\n    spender: [usdc]\n    functions:\n      deposit: { asset: $usdc, amount: $nonzero, receiver: $wallet }\n      withdraw: { receiver: $wallet, mode: [1, 2] }\n    titles: { deposit: \"Deposit {asset}\" }\n",
        tables: &[
            ("calls.<label>.", "Calls"),
            ("calls.<label>.spender.", "Tokens"),
        ],
        notes: GUARD_WORDS,
    },
    Section {
        title: "Portfolio",
        example: "portfolio:\n  watch:\n    router:\n      Deposited: { holder: receiver }\n",
        tables: &[
            ("portfolio.", "Portfolio"),
            ("portfolio.watch.<label>.<event>.", "Watch"),
        ],
        notes: "This section only says when to read again. The positions come from a reader in the package's Rust code.",
    },
    Section {
        title: "Permissions",
        example: "permissions:\n  transactions: [evm]\n  http:\n    - api.example.com\n    - { host: slow.example.com, rate: 4/1s }\n  limits: { timeout_s: 60 }\n  secrets:\n    - name: api-key\n      owner: builder\n      hosts: [api.example.com]\n      header: x-api-key\n",
        tables: &[
            ("permissions.", "Permissions"),
            ("permissions.http[].", "PacedHost"),
            ("permissions.readers.<reader>[].", "HttpGrant"),
            ("permissions.signatures[].", "SignatureCapability"),
            ("permissions.signatures[].domains[].", "SignatureDomain"),
        ],
        notes: "",
    },
    Section {
        title: "Wallet",
        example: "wallet:\n  agent: true\n  default: ask\n  ask_only: true\n  make_on: [connect]\n  note: Trades on your Example account.\n",
        tables: &[
            ("wallet.", "WalletPolicy"),
            ("wallet.deposit.", "OwnerDeposit"),
        ],
        notes: "Most packages leave this out: people sign with their own wallet.",
    },
    Section {
        title: "Limits",
        example: "",
        tables: &[("permissions.limits.", "LimitsConfig")],
        notes: "",
    },
    Section {
        title: "Secrets",
        example: "",
        tables: &[("permissions.secrets[].", "SecretSlot")],
        notes: "",
    },
    Section {
        title: "Skills",
        example: "",
        tables: &[("package.skills[].", "Skill")],
        notes: "",
    },
    Section {
        title: "Parts",
        example: "",
        tables: &[("parts.<part>.", "Part")],
        notes: "",
    },
];

/// The values `Expect` and `ArgCheck` accept; `every_guard_word_compiles`
/// holds each form to them.
const GUARD_WORDS: &str = r#"### What an argument must be

Name an argument as the ABI does. Use its position in quotes (`"0"`) when it has no name, and `order.receiver` for a field of a struct. On an array, every item must match.

| Write | The argument must be | Works on |
| --- | --- | --- |
| `$wallet` | The person's connected wallet. | `address`, `bytes32`, Solana signer accounts |
| `$<label>` | That contract, on the same chain. It needs an address on every chain of this one. | `address` |
| `$package` | Any contract of this package on the same chain. | `address` |
| `$nonzero` | Anything but zero, `false` or empty. | Any EVM argument except a whole struct |
| `1`, `true`, `"0x..."` | Exactly this value. Quote addresses, hex and numbers above 9223372036854775807. | Any EVM argument |
| `1..=5000` | A whole number in this range, both ends included. | EVM integers |
| `{ max: 1000 }` | At most this amount, in base units. Quote numbers above 18446744073709551615. | EVM unsigned integers |
| `{ within: 30m }` | A deadline in unix seconds that has not passed and is at most this far ahead (`s`, `m`, `h` or `d`). | EVM unsigned integers |
| `{ same_as: order.token }` | The value of another argument of the same call. | An EVM argument of the same type |
| `"0x01$any(32)$wallet"` | Exactly these bytes, with the wallet's 20 bytes at `$wallet` and any `n` bytes at `$any(n)`. | `bytes` |
| `[1, 2]`, `[$router, $wallet]` | Any one of these. | As each value |
| `{ token_owner: $wallet }` | A token account that belongs to the person. | Solana accounts |

Solana instructions take only `$wallet` and `{ token_owner: $wallet }`, both on accounts.

### What if a rule cannot say it?

Write the check in Rust: implement `aomi_sdk::guard::Guard`, list it in `package!` and name it with `guard`. It judges every EVM call to the contract, also of a function that `functions` does not list, and every Solana transaction with an instruction that `functions` lists.

### Can `calls` cover contracts found by a `claim` rule?

No. A rule belongs to an address, and a claimed contract's address is not in the file. The build accepts `calls` on such a label and generates its call types, but nothing is checked and the agent isn't told about the functions. Give the contract `addresses` to guard it."#;

/// `text` on one line, `$ref`s aside as the schema has it.
fn line(text: &Value) -> String {
    let text = text.as_str().unwrap_or_default();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn section(page: &mut String, section: &Section, definitions: &Value) {
    let Section {
        title,
        example,
        tables,
        notes,
    } = section;
    writeln!(page, "\n## {title}").unwrap();
    if !example.is_empty() {
        writeln!(page, "\n```yaml\n{example}```").unwrap();
    }
    for (at, name) in *tables {
        let definition = &definitions[name];
        writeln!(page, "\n{}\n", line(&definition["description"])).unwrap();
        page.push_str("| Field | Required | What it does |\n| --- | --- | --- |\n");
        let required = |list: &Value, field: &str| {
            list.as_array()
                .is_some_and(|l| l.iter().any(|f| f == field))
        };
        let one_of = |field: &str| {
            let options = definition["oneOf"].as_array().into_iter().flatten();
            options.into_iter().any(|o| required(&o["required"], field))
        };
        let fields = definition["properties"].as_object().unwrap();
        // Required fields first, as a person writes them.
        let mut fields: Vec<_> = (fields.iter())
            .map(|(field, schema)| {
                let need = match required(&definition["required"], field) {
                    true => "yes",
                    false if one_of(field) => "one of these",
                    false => "no",
                };
                (need == "no", field, need, schema)
            })
            .collect();
        fields.sort_by_key(|(optional, field, ..)| (*optional, field.as_str()));
        for (_, field, need, schema) in fields {
            let does = line(&schema["description"]);
            writeln!(page, "| `{at}{field}` | {need} | {does} |").unwrap();
        }
    }
    if !notes.is_empty() {
        writeln!(page, "\n{notes}").unwrap();
    }
}

fn page() -> String {
    let schema = PackageManifest::schema();
    let mut page = String::from(
        r#"---
title: "aomi.yaml reference"
sidebarTitle: "aomi.yaml"
description: "Every field of the files that control your project, your agents and your packages."
---

{/* Generated from aomi.schema.json by spec/tests/reference.rs in aomi-sdk; do not edit. */}

A project has one `aomi.yaml` at its root, which starts with `project:`. Each package folder has its own, which starts with `package:`.

Quote every address. Anchors, aliases and unknown keys are refused. `aomi build doctor` checks both files.

# Project file
"#,
    );
    for s in PROJECT {
        section(&mut page, s, &schema["definitions"]);
    }
    page.push_str("\n# Package file\n\nOnly `package` is required. The examples below are parts of one file.\n");
    for s in PACKAGE {
        section(&mut page, s, &schema["definitions"]);
    }
    page
}

/// Rewrites a stale page for review and fails, as the schema test does.
#[test]
fn reference_matches_the_schema() {
    let page = page();
    if std::fs::read_to_string(PAGE).unwrap_or_default() != page {
        std::fs::write(PAGE, page).unwrap();
        panic!("docs/aomi-yaml-reference.mdx was stale; rewrote it, review and commit it");
    }
}

/// Every type with fields has its table, and outside code no `{` or `<`
/// is left for MDX to read as markup.
#[test]
fn reference_is_complete_and_valid_mdx() {
    let schema = PackageManifest::schema();
    let shown: BTreeSet<&str> = (PROJECT.iter().chain(PACKAGE))
        .flat_map(|s| s.tables.iter().map(|(_, name)| *name))
        .collect();
    let typed: BTreeSet<&str> = (schema["definitions"].as_object().unwrap().iter())
        // `Expect`'s one-field types are in the table of guard words.
        .filter(|(name, d)| {
            d.get("properties").is_some()
                && !["TokenOwner", "Max", "Within", "SameAs"].contains(&name.as_str())
        })
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(shown, typed);

    let page = page();
    let mut fenced = false;
    for line in page.lines().filter(|line| !line.starts_with("{/*")) {
        fenced ^= line.starts_with("```");
        let prose: String = line.split('`').step_by(2).collect();
        assert!(fenced || !prose.contains(['{', '<']), "{line}");
        let bars = line.matches('|').count();
        assert!(!line.starts_with('|') || bars == 4, "{line}");
    }
}

fn example(sections: &[Section]) -> String {
    sections.iter().map(|s| s.example).collect()
}

fn function(name: &str, inputs: Value, outputs: Value, view: bool) -> Value {
    let mutability = if view { "view" } else { "nonpayable" };
    json!({ "type": "function", "name": name, "stateMutability": mutability,
        "inputs": inputs, "outputs": outputs })
}

/// Writes `abis` under a package folder and compiles `yaml`'s descriptor.
fn compile(yaml: &str, abis: &[(&str, Value)]) -> Result<(), String> {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("abi")).unwrap();
    for (label, abi) in abis {
        let file = folder.path().join(format!("abi/{label}.json"));
        std::fs::write(file, abi.to_string()).unwrap();
    }
    let manifest = PackageManifest::parse(yaml).map_err(|e| e.message)?;
    let compiled = manifest.compile_descriptor(folder.path());
    compiled.map(drop).map_err(|e| e.message)
}

#[test]
fn examples_are_valid() {
    RootManifest::parse(&example(PROJECT)).unwrap();
    let arg = |name: &str, ty: &str| json!({ "name": name, "type": ty });
    let router = json!([
        function("deposit", json!([arg("asset", "address"), arg("amount", "uint256"), arg("receiver", "address")]), json!([]), false),
        function("withdraw", json!([arg("receiver", "address"), arg("mode", "uint8")]), json!([]), false),
        function("isMarket", json!([arg("market", "address")]), json!([arg("", "bool")]), true),
        { "type": "event", "name": "Deposited", "anonymous": false,
          "inputs": [{ "name": "receiver", "type": "address", "indexed": true }] },
    ]);
    let abis = [
        ("router", router),
        ("share", json!([])),
        ("market", json!([])),
    ];
    compile(&example(PACKAGE), &abis).unwrap();
}

#[test]
fn every_guard_word_compiles() {
    let head = "package: { name: p, display_name: P, description: P., version: 1.0.0, engine: ^2.0 }\ncontracts:\n  router: { addresses: { base: \"0x0000000000000000000000000000000000000001\" } }\ncalls:\n  router: { functions: { f: { ";
    let input = |ty: &str| {
        json!([function(
            "f",
            json!([{ "name": "x", "type": ty }]),
            json!([]),
            false
        )])
    };
    for (ty, word) in [
        ("address", "$wallet"),
        ("bytes32", "$wallet"),
        ("address", "$router"),
        ("address", "$package"),
        ("string", "$nonzero"),
        ("uint256", "1"),
        ("bool", "true"),
        ("address", "\"0x0000000000000000000000000000000000000002\""),
        ("uint256", "\"9223372036854775808\""),
        ("uint256", "1..=5000"),
        ("uint256", "{ max: 1000 }"),
        ("uint256", "{ within: 30m }"),
        ("uint256", "{ same_as: x }"),
        ("bytes", "\"0x01$any(32)$wallet\""),
        ("uint8", "[1, 2]"),
        ("address[]", "[$router, $wallet]"),
    ] {
        let yaml = format!("{head}x: {word} }} }} }}\n");
        let compiled = compile(&yaml, &[("router", input(ty))]);
        assert_eq!(compiled, Ok(()), "{word} on {ty}");
    }
}
