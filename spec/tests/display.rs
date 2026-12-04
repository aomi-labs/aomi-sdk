//! Titles, names, tokens and amounts on `[onchain]` (CONTRACT.md §17):
//! each rule packed from a folder as `aomi build` packs it, and the
//! rendering the host runs on a decoded call.

use alloy_dyn_abi::DynSolValue;
use alloy_json_abi::Function;
use alloy_primitives::{Address, U256};
use aomi_spec::display::{Chip, Lookup, Token};
use aomi_spec::{
    BuiltBy, Bundle, Decimals, EvaluatorIds, OwnToken, RejectionCode, ReleaseRejection, TokenEntry,
};
use serde_json::{Value, json};

const AAVE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/aave");
const STAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../examples/solana-stake/packages/solana-stake/idl/staking.json"
);
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" fill="currentColor"/></svg>"#;
const BASE_USDC: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
const WALLET: &str = "0x1111111111111111111111111111111111111111";
const STATE: &str = "8szGkuLTAux9XMgZ2vtY39jVSowEcpBfFfD8hXSEqdGC";
const TICKET: &str = "11111111111111111111111111111111";
const PROGRAM: &str = "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD";

const HEAD: &str = r#"[package]
name = "aave"
description = "Aave v3."
version = "1.0.0"
engine = "^1.1"
chains = ["ethereum", "base"]
skills = [{ id = "aave", path = "skills/aave.md", description = "Aave." }]
"#;

const POOL: &str = r#"
[onchain.pool]
name = "Aave pool"
icon = "icons/pool.svg"
address = { ethereum = "0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2", base = "0xA238Dd80C259a72e81d7e4664a9801593F98d1c5" }
write = ["supply", "withdraw"]

[onchain.pool.title]
supply = "Supply {amount} {asset}"
withdraw = "Withdraw {asset.name} to {to}"
getUserAccountData = "Check position of {user}"

[onchain.pool.amounts]
amount = "asset"

[onchain.usdc]
address = { ethereum = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", base = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913" }
token = "aomi/tokens"

[onchain.ausdc]
address = { base = "0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB" }
token = { symbol = "aUSDC", name = "Aave USDC", decimals = 6, icon = "icons/atoken.svg", underlying = "usdc" }
"#;

const SKILL: &str = "Read getUserAccountData before a withdraw; never getReserveDataExtended.";

/// A folder with `files`, the Aave ABIs and two icons.
fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let base: Vec<(&str, String)> = vec![
        ("abi/pool.json", read(&format!("{AAVE}/abi/pool.json"))),
        (
            "abi/gateway.json",
            read(&format!("{AAVE}/abi/gateway.json")),
        ),
        ("icons/pool.svg", ICON.into()),
        ("icons/atoken.svg", ICON.into()),
        ("skills/aave.md", SKILL.into()),
    ];
    let files = base
        .iter()
        .map(|(p, t)| (*p, t.as_str()))
        .chain(files.iter().copied());
    for (path, text) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn pack(files: &[(&str, &str)]) -> Result<Bundle, ReleaseRejection> {
    let dir = folder(files);
    Bundle::pack(dir.path(), None, &EvaluatorIds, &BuiltBy::spec())
}

/// The Aave package with `extra` appended to `aomi.toml`.
fn aave(extra: &str) -> Result<Bundle, ReleaseRejection> {
    pack(&[("aomi.toml", &format!("{HEAD}{POOL}{extra}"))])
}

/// The refusal of the Aave package with `pool` replacing its `[onchain]`.
fn refused(onchain: &str) -> String {
    let refusal = pack(&[("aomi.toml", &format!("{HEAD}{onchain}"))])
        .err()
        .unwrap();
    refusal.message
}

struct Host;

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
        Some(format!("{}{}", chain[..1].to_uppercase(), &chain[1..]))
    }
    fn wallet(&self, _: &str, address: &str) -> Option<String> {
        (address == WALLET).then(|| "Rabby".into())
    }
    fn token(&self, _: &str, address: &str) -> Option<Token> {
        (address == BASE_USDC).then(usdc)
    }
    fn token_by_symbol(&self, _: &str, _: &str) -> Option<(String, Token)> {
        None
    }
    fn native(&self, _: &str) -> Option<Token> {
        Some(Token {
            symbol: "SOL".into(),
            name: "Solana".into(),
            decimals: 9,
            icon: None,
        })
    }
    fn contract(&self, _: &str, address: &str) -> Option<String> {
        match address {
            STATE => Some("Marinade state".into()),
            // The program's address with its last letter's case changed: a
            // different key.
            "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7ad" => Some("Other program".into()),
            _ => None,
        }
    }
    fn decimals(&self, _: &str, address: &str) -> Option<u8> {
        (address == "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So").then_some(9)
    }
}

fn calldata(signature: &str, values: Vec<DynSolValue>) -> Vec<u8> {
    let function = Function::parse(signature).unwrap();
    let mut data = function.selector().to_vec();
    data.extend(DynSolValue::Tuple(values).abi_encode_params());
    data
}

fn address(text: &str) -> DynSolValue {
    DynSolValue::Address(text.parse::<Address>().unwrap())
}

fn uint(n: u128, bits: usize) -> DynSolValue {
    DynSolValue::Uint(U256::from(n), bits)
}

#[test]
fn names_tokens_and_titles_compile_into_the_descriptor() {
    let bundle = aave("").unwrap();
    let descriptor = bundle.descriptor().unwrap();
    let pool = &descriptor.contracts["pool"];
    assert_eq!(pool.name.as_deref(), Some("Aave pool"));
    assert_eq!(pool.icon.as_deref(), Some("icons/pool.svg"));
    assert_eq!(pool.amounts["amount"], "asset");
    assert_eq!(
        pool.read_titles["getUserAccountData(address)"],
        "Check position of {user}"
    );
    assert_eq!(
        pool.writes[0].title.as_deref(),
        Some("Supply {amount} {asset}")
    );
    let usdc = &descriptor.contracts["usdc"];
    assert_eq!(usdc.token, Some(TokenEntry::Registry("aomi/tokens".into())));
    // Own token decimals are per chain in the descriptor.
    let Some(TokenEntry::Own(OwnToken {
        decimals,
        underlying,
        ..
    })) = &descriptor.contracts["ausdc"].token
    else {
        panic!("ausdc is an own token");
    };
    assert_eq!(decimals, &Decimals::PerChain([("base".into(), 6)].into()));
    assert_eq!(underlying.as_deref(), Some("usdc"));
    // The archived descriptor keeps names and titles, not outputs.
    let file: Value = serde_json::from_slice(bundle.member("descriptor.json").unwrap()).unwrap();
    assert_eq!(file["contracts"]["pool"]["name"], "Aave pool");
    assert!(file["contracts"]["pool"].get("read_outputs").is_none());
    assert!(file["contracts"]["pool"]["read_titles"].is_object());
    // The icons are members.
    assert!(bundle.member("icons/atoken.svg").is_some());
}

#[test]
fn a_write_renders_its_title_and_chips() {
    let bundle = aave("").unwrap();
    let pool = &bundle.descriptor().unwrap().contracts["pool"];
    let data = calldata(
        "supply(address,uint256,address,uint16)",
        vec![
            address(BASE_USDC),
            uint(1_500_000, 256),
            address(WALLET),
            uint(0, 16),
        ],
    );
    let shown = pool.display_call("base", &data, None, &Host).unwrap();
    assert_eq!(shown.title.as_deref(), Some("Supply 1.5 USDC"));
    assert_eq!(
        shown.chips,
        vec![
            Chip::Amount {
                chain: "base".into(),
                address: Some(BASE_USDC.into()),
                amount: "1.5".into(),
                units: Some("1500000".into()),
                whole: Some("1.5".into()),
                decimals: Some(6),
                token: Some(usdc()),
                count: 1,
            },
            Chip::Wallet {
                chain: "base".into(),
                address: WALLET.into(),
                name: "Rabby".into(),
            },
        ]
    );
    let data = calldata(
        "withdraw(address,uint256,address)",
        vec![address(BASE_USDC), uint(u128::MAX, 256), address(WALLET)],
    );
    let shown = pool.display_call("base", &data, None, &Host).unwrap();
    assert_eq!(shown.title.as_deref(), Some("Withdraw USD Coin to Rabby"));
    // The review heading is the same title.
    let descriptor = bundle.descriptor().unwrap();
    let review = descriptor
        .review("aave", "pool", "base", &data, "0", WALLET, &Host)
        .unwrap();
    assert!(
        review.starts_with("Withdraw USD Coin to Rabby\npool.withdraw("),
        "{review}"
    );
    // A call that is none of its writes and reads has no display.
    assert!(
        pool.display_call("base", &[1, 2, 3, 4], None, &Host)
            .is_none()
    );
}

/// The host's lookup, recording each token it vouches for.
#[derive(Default)]
struct Recording(std::cell::RefCell<Vec<String>>);

impl Lookup for Recording {
    fn chain_name(&self, chain: &str) -> Option<String> {
        Host.chain_name(chain)
    }
    fn wallet(&self, chain: &str, address: &str) -> Option<String> {
        Host.wallet(chain, address)
    }
    fn token(&self, chain: &str, address: &str) -> Option<Token> {
        self.0.borrow_mut().push(address.to_owned());
        Host.token(chain, address)
    }
    fn token_by_symbol(&self, chain: &str, symbol: &str) -> Option<(String, Token)> {
        Host.token_by_symbol(chain, symbol)
    }
    fn native(&self, chain: &str) -> Option<Token> {
        Host.native(chain)
    }
    fn contract(&self, chain: &str, address: &str) -> Option<String> {
        Host.contract(chain, address)
    }
    fn decimals(&self, chain: &str, address: &str) -> Option<u8> {
        Host.decimals(chain, address)
    }
}

/// A signing review's heading is the title alone: it renders no chips, so
/// it never looks up a token the title does not show. The host counts the
/// tokens it looked up as shown, and a chip's token would vouch for a
/// literal title (`Supply USDC` over an unrelated asset).
#[test]
fn a_review_heading_resolves_no_chip_tokens() {
    let text = format!("{HEAD}{POOL}").replace(
        "supply = \"Supply {amount} {asset}\"",
        "supply = \"Supply USDC\"",
    );
    let bundle = pack(&[("aomi.toml", &text)]).unwrap_or_else(|e| panic!("{}", e.message));
    let data = calldata(
        "supply(address,uint256,address,uint16)",
        vec![
            address(BASE_USDC),
            uint(1_500_000, 256),
            address(WALLET),
            uint(0, 16),
        ],
    );
    let review = Recording::default();
    let heading = (bundle.descriptor().unwrap())
        .review("aave", "pool", "base", &data, "0", WALLET, &review)
        .unwrap();
    assert!(
        heading.starts_with("Supply USDC\npool.supply("),
        "{heading}"
    );
    assert!(review.0.borrow().is_empty(), "{:?}", review.0.borrow());
    // The trace row's chips do look the token up.
    let row = Recording::default();
    let pool = &bundle.descriptor().unwrap().contracts["pool"];
    let shown = pool.display_call("base", &data, None, &row).unwrap();
    assert_eq!(shown.title.as_deref(), Some("Supply USDC"));
    assert!(!shown.chips.is_empty());
    assert!(row.0.borrow().iter().any(|a| a == BASE_USDC));
}

/// A router whose ABI names two arguments alike and returns unnamed outputs.
const ROUTER_ABI: &str = r#"[
  { "type": "function", "name": "pay", "stateMutability": "nonpayable", "outputs": [],
    "inputs": [{ "name": "to", "type": "address" }, { "name": "amount", "type": "uint256" }, { "name": "to", "type": "address" }, { "name": "token", "type": "address" }] },
  { "type": "function", "name": "quote", "stateMutability": "view",
    "inputs": [{ "name": "token", "type": "address" }],
    "outputs": [{ "name": "", "type": "uint256" }, { "name": "", "type": "address" }] }
]"#;

fn router(onchain: &str) -> Result<Bundle, ReleaseRejection> {
    let text = format!(
        "{HEAD}[onchain.router]\naddress = {{ base = \"0x2222222222222222222222222222222222222222\" }}\nwrite = [\"pay\"]\n{onchain}"
    );
    pack(&[("aomi.toml", &text), ("abi/router.json", ROUTER_ABI)])
}

#[test]
fn a_read_renders_its_inputs_and_outputs() {
    let bundle = router(
        "[onchain.router.title]\nquote = \"Quote {result.0} {result.1}\"\n[onchain.router.amounts]\n\"result.0\" = \"result.1\"\n",
    )
    .unwrap();
    let router = &bundle.descriptor().unwrap().contracts["router"];
    let data = calldata("quote(address)", vec![address(WALLET)]);
    let output =
        DynSolValue::Tuple(vec![uint(2_500_000, 256), address(BASE_USDC)]).abi_encode_params();
    let shown = router
        .display_call("base", &data, Some(&output), &Host)
        .unwrap();
    assert_eq!(shown.title.as_deref(), Some("Quote 2.5 USDC"));
    // Without its return data the title does not render; the input's chip does.
    let shown = router.display_call("base", &data, None, &Host).unwrap();
    assert_eq!(shown.title, None);
    assert!(matches!(&shown.chips[..], [Chip::Wallet { name, .. }] if name == "Rabby"));
    // Named outputs, on Aave.
    let bundle = aave("").unwrap();
    let pool = &bundle.descriptor().unwrap().contracts["pool"];
    let data = calldata("getUserAccountData(address)", vec![address(WALLET)]);
    let output = DynSolValue::Tuple((0..6).map(|i| uint(i, 256)).collect()).abi_encode_params();
    let shown = pool
        .display_call("base", &data, Some(&output), &Host)
        .unwrap();
    assert_eq!(shown.title.as_deref(), Some("Check position of Rabby"));
    // A write's bytes under a read's selector are not that read.
    let supply = calldata(
        "supply(address,uint256,address,uint16)",
        vec![
            address(BASE_USDC),
            uint(1, 256),
            address(WALLET),
            uint(0, 16),
        ],
    );
    let shown = pool
        .display_call("base", &supply, Some(&output), &Host)
        .unwrap();
    assert_eq!(shown.title.as_deref(), Some("Supply 0.000001 USDC"));
}

#[test]
fn display_keys_need_engine_1_1() {
    let text = format!("{HEAD}{POOL}").replace("engine = \"^1.1\"", "engine = \"^1.0\"");
    let refusal = pack(&[("aomi.toml", &text)]).err().unwrap();
    assert_eq!(
        refusal.code,
        RejectionCode::EngineInvalid,
        "{}",
        refusal.message
    );
    assert_eq!(
        refusal.message,
        "[onchain.ausdc] token needs aomi:package 1.1, and engine ^1.0 admits 1.0: write engine = \"^1.1\""
    );
}

#[test]
fn names_icons_and_tokens_are_checked() {
    let pool = r#"
[onchain.pool]
address = { base = "0xA238Dd80C259a72e81d7e4664a9801593F98d1c5" }
write = ["supply"]
"#;
    let with = |extra: &str| refused(&format!("{pool}{extra}"));
    let token = |table: &str| {
        refused(&format!(
            "[onchain.coin]\naddress = {{ base = \"0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB\" }}\ntoken = {table}\n"
        ))
    };
    assert!(
        with("name = \"An Aave pool name that is far too long\"")
            .contains("name: 1 to 32 characters")
    );
    assert!(with("name = \"Pool {x}\"").contains("without braces"));
    assert!(token("\"acme/tokens\"").contains("a reference is \"aomi/tokens\""));
    assert!(token("{ symbol = \"US DC\", name = \"x\", decimals = 6 }").contains("ASCII"));
    assert!(
        token("{ symbol = \"USDCUSDCUSDCUSDCX\", name = \"x\", decimals = 6 }").contains("1 to 16")
    );
    assert!(token("{ symbol = \"X\", name = \"\", decimals = 6 }").contains("token name"));
    assert!(token("{ symbol = \"X\", name = \"X\", decimals = 40 }").contains("at most 36"));
    assert!(
        token("{ symbol = \"X\", name = \"X\", decimals = { ethereum = 6 } }")
            .contains("one per chain of address (base)")
    );
    assert!(
        token("{ symbol = \"X\", name = \"X\", decimals = 6, underlying = \"coin\" }")
            .contains("underlying coin is not another token entry")
    );
    assert!(
        token("{ symbol = \"X\", name = \"X\", decimals = 6, colour = \"red\" }")
            .contains("did not match any variant")
    );
    let icon = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#ff0000" d="M0 0h24v24H0z"/></svg>"##;
    let text = format!("{HEAD}{pool}icon = \"icons/red.svg\"\n");
    let refusal = pack(&[("aomi.toml", &text), ("icons/red.svg", icon)])
        .err()
        .unwrap();
    assert!(
        refusal.message.starts_with("icon icons/red.svg:"),
        "{}",
        refusal.message
    );
    let missing = format!("{HEAD}{pool}icon = \"icons/none.svg\"\n");
    let refusal = pack(&[("aomi.toml", &missing)]).err().unwrap();
    assert!(
        refusal.message.contains("icons/none.svg"),
        "{}",
        refusal.message
    );
}

#[test]
fn titles_name_only_values_they_can_show() {
    let pool = |write: &str, title: &str| {
        refused(&format!(
            "[onchain.pool]\naddress = {{ base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }}\nwrite = [{write:?}]\n[onchain.pool.title]\n{title}\n"
        ))
    };
    let cases = [
        (
            "supply",
            "borrow = \"Borrow\"",
            "title borrow is not one of its writes or view functions",
        ),
        (
            "supply",
            "supply = \"Supply {amount}\"",
            "{amount} is a number bound to no token",
        ),
        (
            "supply",
            "supply = \"Supply {referralCode}\"",
            "{referralCode} is a number bound to no token",
        ),
        (
            "supply",
            "supply = \"Supply {asset} for {owner}\"",
            "{owner} is not one of its values",
        ),
        (
            "withdraw",
            "withdraw = \"Withdraw {result.0}\"",
            "only reads have outputs",
        ),
        (
            "supply",
            "getUserAccountData = \"Check {result.healthFactor}\"",
            "{result.healthFactor} is a number bound to no token",
        ),
        ("supply", "supply = \"{asset} supply\"", "start with a word"),
        (
            "supply",
            "supply = \"Supply {asset} into the Aave v3 pool on the Base chain\"",
            "at most 48",
        ),
        ("supply", "supply = \"Supply {asset\"", "not closed"),
    ];
    for (write, title, message) in cases {
        let refusal = pool(write, title);
        assert!(refusal.contains(message), "{title}: {refusal}");
    }
    let address_only = refused(
        "[onchain.coin]\naddress = { base = \"0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB\" }\n[onchain.coin.amounts]\namount = \"asset\"\n",
    );
    assert!(
        address_only.contains("amounts needs abi/coin.json"),
        "{address_only}"
    );
}

#[test]
fn amounts_bind_where_both_exist() {
    let pool = |amounts: &str| {
        refused(&format!(
            "[onchain.pool]\naddress = {{ base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }}\nwrite = [\"supply\"]\n[onchain.pool.amounts]\n{amounts}\n"
        ))
    };
    assert!(
        pool("amount = \"onBehalf\"")
            .contains("no write or read has an integer amount and an address onBehalf")
    );
    assert!(pool("asset = \"amount\"").contains("no write or read has an integer asset"));
    assert!(pool("ltv = \"user\"").contains("no write or read"));
    // A read's output binds to a read's address input or output.
    router("[onchain.router.amounts]\n\"result.0\" = \"token\"\n").unwrap();
    router("[onchain.router.amounts]\n\"result.0\" = \"result.1\"\n").unwrap();
}

#[test]
fn the_onchain_file_merges_into_the_manifest() {
    let gateway = r#"
[onchain.gateway]
name = "Aave gateway"
address = { base = "0xa0d9C1E9E48Ca30c8d8C3B5D69FF5dc1f6DFfC24" }
write = ["depositETH"]
native_value = ["depositETH"]
"#;
    let text = format!(
        "{}{POOL}",
        HEAD.replace("chains = [", "onchain = \"onchain.toml\"\nchains = [")
    );
    let bundle = pack(&[("aomi.toml", &text), ("onchain.toml", gateway)]).unwrap();
    let manifest = bundle.manifest();
    assert_eq!(manifest.onchain_file.as_deref(), Some("onchain.toml"));
    assert!(manifest.onchain.contains_key("gateway") && manifest.onchain.contains_key("pool"));
    assert!(bundle.member("onchain.toml").is_some());
    // The row's manifest holds the merged sections and no include.
    assert!(manifest.json["onchain"]["gateway"].is_object());
    assert!(manifest.json["package"].get("onchain").is_none());
    let stored = aomi_spec::PackageManifest::stored(&manifest.json).unwrap();
    assert_eq!(stored.onchain, manifest.onchain);
    // The bundle reopens from its own members.
    Bundle::open(bundle.bytes().to_vec(), &EvaluatorIds).unwrap();

    let refuse = |include: &str, file: Option<&str>| {
        let text = format!(
            "{}{POOL}",
            HEAD.replace("chains = [", &format!("onchain = {include}\nchains = ["))
        );
        let mut files = vec![("aomi.toml", text.as_str())];
        files.extend(file.map(|f| ("extra.toml", f)));
        pack(&files).err().unwrap().message
    };
    assert!(refuse("\"extra.toml\"", None).contains("extra.toml is not in the bundle"));
    assert!(refuse("\"extra.toml\"", Some("[onchain.pool]\naddress = { base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\n")).contains("[onchain.pool] is in both aomi.toml and extra.toml"));
    assert!(
        refuse("\"extra.toml\"", Some("[package]\nname = \"x\"\n"))
            .contains("only [onchain] sections")
    );
    assert!(refuse("\"extra.json\"", None).contains("is a .toml file"));
    assert!(refuse("\"../extra.toml\"", None).contains("plain relative path"));
    assert!(refuse("1", None).contains("[package] onchain is a path"));
}

#[test]
fn untitled_lists_writes_and_skill_named_reads() {
    let text =
        format!("{HEAD}{POOL}").replace("getUserAccountData = \"Check position of {user}\"\n", "");
    let bundle = pack(&[("aomi.toml", &text)]).unwrap();
    assert_eq!(
        bundle.untitled(&[]),
        vec!["[onchain.pool] read getUserAccountData"]
    );
    let bare =
        format!("{HEAD}{POOL}").replace("withdraw = \"Withdraw {asset.name} to {to}\"\n", "");
    let bundle = pack(&[("aomi.toml", &bare)]).unwrap();
    assert_eq!(bundle.untitled(&[]), vec!["[onchain.pool] write withdraw"]);
    assert!(aave("").unwrap().untitled(&[]).is_empty());
}

const SOLANA: &str = r#"[package]
name = "stake"
description = "Marinade."
version = "1.0.0"
engine = "^1.1"
chains = ["solana"]

[onchain.staking]
name = "Marinade"
address = { solana = "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD" }
write = ["deposit", "liquid_unstake"]

[onchain.staking.title]
deposit = "Stake {lamports} SOL"
liquid_unstake = "Unstake {msol_amount} {msol_mint}"
TicketAccountData = "Check ticket for {result.lamportsAmount} SOL"

[onchain.staking.amounts]
lamports = "native"
msol_amount = "msol_mint"
"result.lamportsAmount" = "native"

[onchain.state]
name = "Marinade state"
address = { solana = "8szGkuLTAux9XMgZ2vtY39jVSowEcpBfFfD8hXSEqdGC" }
account = true
"#;

fn solana(text: &str, plain_idl: bool) -> Result<Bundle, ReleaseRejection> {
    let idl = read(STAKE);
    let mut files = vec![("aomi.toml", text), ("idl/staking.json", idl.as_str())];
    if plain_idl {
        files.push(("idl/state.json", idl.as_str()));
    }
    pack(&files)
}

#[test]
fn solana_instructions_and_accounts_render() {
    let bundle = solana(SOLANA, false).unwrap();
    let descriptor = bundle.descriptor().unwrap();
    assert!(descriptor.contracts["state"].account);
    let staking = &descriptor.contracts["staking"];
    let deposit = staking.writes.iter().find(|w| w.name == "deposit").unwrap();
    assert_eq!(deposit.accounts[0], "state");
    let mut data = hex::decode(&deposit.selector[2..]).unwrap();
    data.extend(1_500_000_000u64.to_le_bytes());
    let accounts: Vec<String> = (0..deposit.accounts.len())
        .map(|_| STATE.to_owned())
        .collect();
    let shown = staking.display_ix(&accounts, &data, &Host).unwrap();
    assert_eq!(shown.title.as_deref(), Some("Stake 1.5 SOL"));
    assert!(
        matches!(&shown.chips[0], Chip::Amount { address: None, amount, .. } if amount == "1.5")
    );

    let unstake = staking
        .writes
        .iter()
        .find(|w| w.name == "liquid_unstake")
        .unwrap();
    let mut data = hex::decode(&unstake.selector[2..]).unwrap();
    data.extend(2_000_000_000u64.to_le_bytes());
    let mut accounts: Vec<String> = (0..unstake.accounts.len())
        .map(|_| STATE.to_owned())
        .collect();
    accounts[1] = "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So".into();
    let shown = staking.display_ix(&accounts, &data, &Host).unwrap();
    assert_eq!(shown.title.as_deref(), Some("Unstake 2 mSoL…m7So"));

    let ticket = json!({ "stateAddress": STATE, "beneficiary": STATE, "lamportsAmount": 250_000_000u64, "createdEpoch": 1 });
    let shown = staking
        .display_account("TicketAccountData", TICKET, &ticket, &Host)
        .unwrap();
    assert_eq!(shown.title.as_deref(), Some("Check ticket for 0.25 SOL"));
    assert!(
        staking
            .display_account("Nothing", TICKET, &ticket, &Host)
            .is_none()
    );
}

#[test]
fn solana_rules_are_checked() {
    let error = |from: &str, to: &str| {
        solana(&SOLANA.replace(from, to), false)
            .err()
            .unwrap()
            .message
    };
    assert!(
        error("TicketAccountData =", "Ticket =").contains("not one of its writes or account types")
    );
    assert!(error("Stake {lamports} SOL", "Stake {lamports.name}").contains("is not a token"));
    assert!(
        error("Stake {lamports} SOL", "Stake {transfer_from} {result.x}")
            .contains("only reads have outputs")
    );
    assert!(
        error(
            "account = true",
            "account = true\n[onchain.state.title]\nx = \"y\""
        )
        .contains("plain Solana account")
    );
    assert!(error("chains = [\"solana\"]", "chains = [\"solana\", \"base\"]\n[onchain.evm]\naddress = { base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\naccount = true").contains("plain Solana account"));
    let with_idl = solana(SOLANA, true).err().unwrap().message;
    assert!(with_idl.contains("plain Solana account"), "{with_idl}");
}

mod tool {
    use aomi_sdk::bindings::aomi::package::types::ToolDef;
    use aomi_sdk::{Ctx, Outcome, Result, Tool};
    use aomi_spec::display::{Chip, ToolDisplay, ToolOutcome, ToolView};
    use serde::Deserialize;
    use serde_json::{Value, json};

    #[aomi_sdk::fields]
    #[derive(Deserialize, schemars::JsonSchema)]
    pub struct Args {
        #[aomi(chain)]
        chain_id: u64,
        #[aomi(token = "chain_id")]
        token_in: String,
        #[aomi(token = "chain_id")]
        token_out: String,
        /// Whole tokens, such as 0.46.
        #[aomi(amount = "token_in")]
        amount_in: String,
        #[aomi(wallet)]
        wallet: Option<String>,
        slippage_bps: Option<u32>,
    }

    /// The `data` value's shape, for its schema only.
    #[aomi_sdk::fields]
    #[derive(schemars::JsonSchema)]
    #[expect(dead_code, reason = "only its schema is used")]
    pub struct Out {
        #[aomi(amount_raw = "token_out")]
        amount_out: String,
    }

    pub struct Swap;

    impl Tool for Swap {
        const NAME: &'static str = "swap_prepare";
        const DESCRIPTION: &'static str = "Prepare a swap.";
        type Args = Args;

        async fn run(args: Args, _: &Ctx) -> Result<Outcome> {
            let _ = (args.chain_id, args.token_in, args.token_out, args.amount_in);
            let _ = (args.wallet, args.slippage_bps);
            Ok(Outcome::data(json!({})))
        }

        fn result_schema() -> Option<schemars::Schema> {
            aomi_sdk::result_schema::<Out>()
        }
    }

    #[test]
    fn annotated_fields_reach_the_schema_and_render() {
        let schema: Value = serde_json::from_str(&ToolDef::of::<Swap>().schema).unwrap();
        let fields = &schema["properties"];
        assert_eq!(fields["chain_id"]["x-aomi"], "chain");
        assert_eq!(fields["token_in"]["x-aomi"], json!({ "token": "chain_id" }));
        assert_eq!(
            fields["amount_in"]["x-aomi"],
            json!({ "amount": "token_in" })
        );
        assert_eq!(fields["wallet"]["x-aomi"], "wallet");
        assert!(fields["slippage_bps"].get("x-aomi").is_none());
        let result = &schema["x-aomi"]["result"]["properties"]["amount_out"];
        assert_eq!(result["x-aomi"], json!({ "amount_raw": "token_out" }));

        let title = "Swap {amount_in} {token_in} for {token_out}";
        let display = ToolDisplay {
            title: Some(title.into()),
            icon: None,
            group: Some("wallet".into()),
            writes: false,
        };
        ToolView::of(&schema, &display).unwrap();
        let args = json!({ "chain_id": 8453, "token_in": super::BASE_USDC, "token_out": super::BASE_USDC, "amount_in": "2" });
        let out = json!({ "amount_out": "1990000" });
        let data = ToolOutcome::Data(&out);
        let shown =
            ToolView::of(&schema, &display)
                .unwrap()
                .display(&args, data, "8453", &super::Host);
        assert_eq!(shown.title.as_deref(), Some("Swap 2 USDC for USDC"));
        assert!(matches!(&shown.chips[0], Chip::Amount { amount, .. } if amount == "2"));
        let got = ToolDisplay {
            title: Some("Got {result.amount_out} {token_out}".into()),
            ..display.clone()
        };
        let shown = ToolView::of(&schema, &got)
            .unwrap()
            .display(&args, data, "8453", &super::Host);
        assert_eq!(shown.title.as_deref(), Some("Got 1.99 USDC"));
        // Without its result the title does not render; the chips do.
        let pending = ToolOutcome::Pending;
        let shown =
            ToolView::of(&schema, &got)
                .unwrap()
                .display(&args, pending, "8453", &super::Host);
        assert_eq!((shown.title, shown.chips.len()), (None, 1));

        // The provider never sees x-aomi.
        let provider = aomi_spec::tool_schema::normalize_tool_schema(schema.clone());
        assert!(!provider.to_string().contains("x-aomi"));
        let refused = ToolView::of(
            &schema,
            &ToolDisplay {
                title: Some("Swap {slippage_bps}".into()),
                ..display
            },
        );
        assert!(refused.unwrap_err().contains("bound to no token"));
    }
}

/// RV-SDK's blockers (notes/unified-packages/trace/REVIEW-RV-SDK.md), each
/// red on 8.1.0 `a5f79ad`.
mod review {
    use super::*;
    use aomi_spec::TokenRegistry;

    #[test]
    fn a_wallet_or_contract_is_never_a_token_name() {
        let pool = aave("").unwrap();
        let data = calldata(
            "withdraw(address,uint256,address)",
            vec![address(WALLET), uint(1, 256), address(WALLET)],
        );
        let shown = pool.descriptor().unwrap().contracts["pool"]
            .display_call("base", &data, None, &Host)
            .unwrap();
        assert_eq!(
            shown.title.as_deref(),
            Some("Withdraw 0x1111…1111 to Rabby")
        );
    }

    #[test]
    fn names_and_titles_show_as_written() {
        let pool = "[onchain.pool]\naddress = { base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\nwrite = [\"supply\"]\n";
        let refusal = refused(&format!("{pool}name = \"Aave\u{202e}loop\"\n"));
        assert!(refusal.contains("invisible"), "{refusal}");
        let token = |table: &str| {
            refused(&format!(
                "[onchain.coin]\naddress = {{ base = \"0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB\" }}\ntoken = {table}\n"
            ))
        };
        assert!(
            token("{ symbol = \"USD\u{0421}\", name = \"x\", decimals = 6 }").contains("ASCII")
        );
        assert!(
            token("{ symbol = \"X\", name = \"A\u{200b}B\", decimals = 6 }").contains("invisible")
        );
        let refusal = refused(&format!(
            "{pool}[onchain.pool.title]\nsupply = \"Supply\u{2066} {{asset}}\"\n"
        ));
        assert!(refusal.contains("invisible"), "{refusal}");
    }

    #[test]
    fn two_arguments_alike_are_never_shown() {
        let refusal = router("[onchain.router.title]\npay = \"Pay {to}\"\n")
            .err()
            .unwrap();
        assert!(
            refusal.message.contains("names two values"),
            "{}",
            refusal.message
        );
        let refusal = router("[onchain.router.amounts]\namount = \"to\"\n")
            .err()
            .unwrap();
        assert!(
            refusal.message.contains("no write or read"),
            "{}",
            refusal.message
        );
        // The other arguments still show; the repeated ones give no chip.
        let bundle = router(
            "[onchain.router.title]\npay = \"Pay {amount} {token}\"\n[onchain.router.amounts]\namount = \"token\"\n",
        )
        .unwrap();
        let router = &bundle.descriptor().unwrap().contracts["router"];
        let data = calldata(
            "pay(address,uint256,address,address)",
            vec![
                address(WALLET),
                uint(3_000_000, 256),
                address(WALLET),
                address(BASE_USDC),
            ],
        );
        let shown = router.display_call("base", &data, None, &Host).unwrap();
        assert_eq!(shown.title.as_deref(), Some("Pay 3 USDC"));
        assert!(!shown.chips.iter().any(|c| matches!(c, Chip::Wallet { .. })));
    }

    #[test]
    fn an_argument_and_an_account_alike_bind_nothing() {
        // `msol_mint` names an account; an argument of that name would make
        // both ambiguous: an amount binding to it applies nowhere.
        let mut idl: Value = serde_json::from_str(&read(STAKE)).unwrap();
        let instructions = idl["instructions"].as_array_mut().unwrap();
        let unstake = instructions
            .iter_mut()
            .find(|ix| ix["name"] == "liquid_unstake")
            .unwrap();
        unstake["args"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "name": "msol_mint", "type": "pubkey" }));
        let idl = idl.to_string();
        let solana = |text: &str| {
            let files = [("aomi.toml", text), ("idl/staking.json", idl.as_str())];
            pack(&files).err().unwrap().message
        };
        let refusal = solana(SOLANA);
        assert!(
            refusal.contains("{msol_amount} is a number bound to no token"),
            "{refusal}"
        );
        let text = SOLANA.replace(
            "Unstake {msol_amount} {msol_mint}",
            "Unstake to {msol_mint}",
        );
        let refusal = solana(&text);
        assert!(
            refusal.contains("{msol_mint} names two values"),
            "{refusal}"
        );
    }

    #[test]
    fn a_chain_without_the_contract_has_no_display() {
        let pool = aave("").unwrap();
        let data = calldata(
            "supply(address,uint256,address,uint16)",
            vec![
                address(BASE_USDC),
                uint(1, 256),
                address(WALLET),
                uint(0, 16),
            ],
        );
        let pool = &pool.descriptor().unwrap().contracts["pool"];
        assert!(pool.display_call("polygon", &data, None, &Host).is_none());
    }

    #[test]
    fn solana_keys_compare_exactly_and_the_account_read_is_no_chip() {
        let bundle = solana(SOLANA, false).unwrap();
        let staking = &bundle.descriptor().unwrap().contracts["staking"];
        let other = "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7ad";
        let ticket = json!({ "stateAddress": STATE, "beneficiary": TICKET, "lamportsAmount": 1, "createdEpoch": 1 });
        let shown = staking
            .display_account("TicketAccountData", TICKET, &ticket, &Host)
            .unwrap();
        assert!(
            matches!(&shown.chips[1..], [Chip::Contract { name, .. }] if name == "Marinade state")
        );
        // The program itself is no chip; a key differing only in case is.
        let ticket = json!({ "stateAddress": PROGRAM, "beneficiary": other, "lamportsAmount": 1, "createdEpoch": 1 });
        let shown = staking
            .display_account("TicketAccountData", TICKET, &ticket, &Host)
            .unwrap();
        assert!(
            matches!(&shown.chips[1..], [Chip::Contract { name, .. }] if name == "Other program")
        );
    }

    #[test]
    fn engine_ranges_admitting_1_0_take_no_1_1_key() {
        let engine = |engine: &str, text: &str| {
            text.replace("engine = \"^1.1\"", &format!("engine = \"{engine}\""))
        };
        let refusal = pack(&[("aomi.toml", &engine("^1.0.1", &format!("{HEAD}{POOL}")))])
            .err()
            .unwrap();
        assert_eq!(
            refusal.code,
            RejectionCode::EngineInvalid,
            "{}",
            refusal.message
        );
        let plain = "[onchain.pool]\naddress = { base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\nwrite = [\"supply\"]\n";
        for key in ["account = false\n", "[onchain.pool.amounts]\n"] {
            let text = engine("^1.0", &format!("{HEAD}{plain}{key}"));
            let refusal = pack(&[("aomi.toml", &text)]).err().unwrap();
            assert_eq!(refusal.code, RejectionCode::EngineInvalid, "{key}");
        }
        let text = engine(
            "^1.0",
            &format!("{HEAD}{plain}[onchain.pool.title]\nsupply = \"Supply {{asset.name}}\"\n"),
        );
        assert!(
            pack(&[("aomi.toml", &text)])
                .err()
                .unwrap()
                .message
                .contains("^1.1")
        );
    }

    #[test]
    fn a_1_0_release_with_a_write_title_still_opens() {
        // 1.0 took trailing spaces and counted characters as written.
        let plain = "[onchain.pool]\naddress = { base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\nwrite = [\"supply\", \"withdraw\"]\n[onchain.pool.title]\nsupply = \"Supply {asset} \"\nwithdraw = \"Pay {asset} {to} {asset} {to} {asset} {to}\"\n";
        let text = format!("{HEAD}{plain}").replace("engine = \"^1.1\"", "engine = \"^1.0\"");
        let bundle = pack(&[("aomi.toml", &text)]).unwrap();
        let reopened = Bundle::open(bundle.bytes().to_vec(), &EvaluatorIds).unwrap();
        let pool = &reopened.descriptor().unwrap().contracts["pool"];
        let data = calldata(
            "supply(address,uint256,address,uint16)",
            vec![
                address(BASE_USDC),
                uint(1, 256),
                address(WALLET),
                uint(0, 16),
            ],
        );
        let shown = pool.display_call("base", &data, None, &Host).unwrap();
        assert_eq!(shown.title.as_deref(), Some("Supply USDC "));
        // Under ^1.1 both are refused.
        assert!(pack(&[("aomi.toml", &format!("{HEAD}{plain}"))]).is_err());
    }

    #[test]
    fn widths_count_each_placeholder_as_six() {
        let title = |title: &str| {
            let text = format!("{HEAD}{POOL}").replace("Supply {amount} {asset}", title);
            pack(&[("aomi.toml", &text)])
        };
        // 36 characters + two placeholders = 48; one more is 49.
        let fits = format!("Supply {{amount}} {{asset}} {}", "x".repeat(27));
        assert!(title(&fits).is_ok());
        let over = title(&format!("{fits}x")).err().unwrap().message;
        assert!(over.contains("49 wide"), "{over}");
        // A long source can fit; short placeholders still count six.
        let long = "Swap {amount} {asset} for {asset} to {onBehalfOf}";
        assert!(long.chars().count() > 48 && title(long).is_ok());
    }

    /// The registry: aomi/tokens' USDC on Base.
    fn registry() -> TokenRegistry {
        let text = "[package]\nname = \"tokens\"\ndescription = \"Tokens.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"base\"]\n[onchain.usdc]\naddress = { base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }\ntoken = { symbol = \"USDC\", name = \"USD Coin\", decimals = 6 }\n";
        let bundle = pack(&[("aomi.toml", text)]).unwrap();
        TokenRegistry::of(bundle.descriptor().unwrap()).unwrap()
    }

    #[test]
    fn token_entries_are_held_against_the_registry() {
        let registry = registry();
        // aave's USDC ref has an Ethereum address the registry lacks.
        let bundle = aave("").unwrap();
        let refusal = bundle.check_tokens("aomi", &registry).unwrap_err().message;
        assert!(
            refusal.contains("has no token at 0xa0b8") && refusal.contains("ethereum"),
            "{refusal}"
        );
        let only_base = format!("{HEAD}{POOL}").replace(
            "address = { ethereum = \"0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48\", base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }",
            "address = { base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }",
        );
        let bundle = pack(&[("aomi.toml", &only_base)]).unwrap();
        bundle.check_tokens("aomi", &registry).unwrap();
        // An own token may not read as a registry token elsewhere.
        for (symbol, name) in [
            ("USDC", "Mine"),
            ("uSDc", "Mine"),
            ("U5DC", "Mine"),
            ("MINE", "USD Coin"),
        ] {
            let text = only_base.replace(
                "symbol = \"aUSDC\", name = \"Aave USDC\"",
                &format!("symbol = \"{symbol}\", name = \"{name}\""),
            );
            let bundle = pack(&[("aomi.toml", &text)]).unwrap();
            let refusal = bundle.check_tokens("acme", &registry).err();
            let expect = symbol != "U5DC";
            assert_eq!(refusal.is_some(), expect, "{symbol} {name}");
        }
        // Nor declare a registry address as its own.
        let own = only_base.replace(
            "token = \"aomi/tokens\"",
            "token = { symbol = \"USDC\", name = \"Fake\", decimals = 6 }",
        );
        let refusal = pack(&[("aomi.toml", &own)])
            .unwrap()
            .check_tokens("acme", &registry)
            .unwrap_err()
            .message;
        assert!(
            refusal.contains("write token = \"aomi/tokens\""),
            "{refusal}"
        );
        // The registry's own release passes against itself.
        let text = "[package]\nname = \"tokens\"\ndescription = \"Tokens.\"\nversion = \"1.0.1\"\nengine = \"^1.1\"\nchains = [\"base\"]\n[onchain.usdc]\naddress = { base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }\ntoken = { symbol = \"USDC\", name = \"USD Coin\", decimals = 6 }\n";
        pack(&[("aomi.toml", text)])
            .unwrap()
            .check_tokens("local", &registry)
            .unwrap();
    }

    #[test]
    fn one_label_per_address() {
        let twice = format!(
            "{POOL}[onchain.other]\naddress = {{ base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }}\n"
        );
        let refusal = pack(&[("aomi.toml", &format!("{HEAD}{twice}"))])
            .err()
            .unwrap();
        assert!(
            refusal.message.contains("one label per contract"),
            "{}",
            refusal.message
        );
    }

    #[test]
    fn approval_covers_icon_bytes() {
        let other = ICON.replace("r=\"9\"", "r=\"8\"");
        let a = aave("").unwrap().envelope();
        let b = pack(&[
            ("aomi.toml", &format!("{HEAD}{POOL}")),
            ("icons/atoken.svg", &other),
        ])
        .unwrap()
        .envelope();
        assert_ne!(a.hash(), b.hash());
        let icons = &a.onchain.as_ref().unwrap().icons;
        assert_eq!(
            icons.keys().collect::<Vec<_>>(),
            ["icons/atoken.svg", "icons/pool.svg"]
        );
    }

    #[test]
    fn every_icon_location_takes_the_static_rule() {
        let moving = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M0 0h1"><animate attributeName="fill" to="red"/></path></svg>"#;
        let base = format!("{HEAD}{POOL}");
        let package = base.replace(
            "version = \"1.0.0\"",
            "version = \"1.0.0\"\nicon = \"icons/bad.svg\"",
        );
        let tool = format!("{base}[tools.swap]\nicon = \"icons/bad.svg\"\n");
        for text in [
            package,
            base.replace("icons/pool.svg", "icons/bad.svg"),
            base.replace("icons/atoken.svg", "icons/bad.svg"),
            tool,
        ] {
            let refusal = pack(&[("aomi.toml", &text), ("icons/bad.svg", moving)])
                .err()
                .unwrap();
            assert!(
                refusal.message.contains("<animate> is not allowed"),
                "{}",
                refusal.message
            );
        }
        let sized = |size: usize| {
            let head = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><!--"#;
            format!(
                "{head}{}--></svg>",
                "x".repeat(size - head.len() - "--></svg>".len())
            )
        };
        let token = base.replace("icons/atoken.svg", "icons/big.svg");
        assert!(pack(&[("aomi.toml", &token), ("icons/big.svg", &sized(8192))]).is_ok());
        let refusal = pack(&[("aomi.toml", &token), ("icons/big.svg", &sized(8193))])
            .err()
            .unwrap();
        assert!(
            refusal.message.contains("8 KB for a token icon"),
            "{}",
            refusal.message
        );
        // A contract icon has the package cap.
        let contract = base.replace("icons/pool.svg", "icons/big.svg");
        assert!(pack(&[("aomi.toml", &contract), ("icons/big.svg", &sized(9000))]).is_ok());
    }

    /// A program whose account names its struct by another name.
    const MARKET_IDL: &str = r#"{
  "address": "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD",
  "metadata": { "name": "market", "version": "0.1.0" },
  "instructions": [],
  "accounts": [{ "name": "Market", "discriminator": [1, 2, 3, 4, 5, 6, 7, 8], "type": { "defined": { "name": "MarketState" } } }],
  "types": [{ "name": "MarketState", "type": { "kind": "struct", "fields": [
    { "name": "mint", "type": "pubkey" },
    { "name": "amount", "type": "u64" },
    { "name": "fee", "type": { "option": "u64" } },
    { "name": "admin", "type": { "coption": "pubkey" } }
  ] } }]
}"#;

    fn market(title: &str) -> Result<Bundle, ReleaseRejection> {
        let text = format!(
            "[package]\nname = \"market\"\ndescription = \"M.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"solana\"]\n[onchain.market]\naddress = {{ solana = \"MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD\" }}\n[onchain.market.title]\nMarket = \"{title}\"\n[onchain.market.amounts]\n\"result.amount\" = \"result.mint\"\n"
        );
        pack(&[("aomi.toml", &text), ("idl/market.json", MARKET_IDL)])
    }

    #[test]
    fn an_account_type_alias_resolves_as_the_decoder_does() {
        let bundle = market("Check {result.amount} {result.mint}").unwrap();
        let program = &bundle.descriptor().unwrap().contracts["market"];
        let msol = "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So";
        // `fee` is an absent option: not named, it does not matter.
        let fields =
            json!({ "mint": msol, "amount": 2_000_000_000u64, "fee": null, "admin": null });
        let shown = program
            .display_account("Market", TICKET, &fields, &Host)
            .unwrap();
        assert_eq!(shown.title.as_deref(), Some("Check 2 mSoL…m7So"));
        // The decoder reads no coption: neither does a title.
        let refusal = market("Check {result.admin}").err().unwrap().message;
        assert!(
            refusal.contains("{result.admin} is coption<pubkey>"),
            "{refusal}"
        );
    }
}

/// RV-SDK2's findings (notes/unified-packages/trace/REVIEW-RV-SDK2.md),
/// including its five pack checks: each red on `9b9a55f`.
mod review2 {
    use super::*;
    use aomi_spec::TokenRegistry;

    /// `aomi.toml` of the Aave head under `engine`.
    fn under(engine: &str, onchain: &str) -> String {
        format!("{HEAD}{onchain}").replace("engine = \"^1.1\"", &format!("engine = \"{engine}\""))
    }

    #[test]
    fn line_and_paragraph_separators_are_refused() {
        let pool = "[onchain.pool]\naddress = { base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\nwrite = [\"supply\"]\n";
        let refusal = refused(&format!("{pool}name = \"Aave\u{2028}pool\"\n"));
        assert!(refusal.contains("invisible"), "{refusal}");
        let refusal = refused(&format!(
            "{pool}[onchain.pool.title]\nsupply = \"Supply\u{2029}{{asset}}\"\n"
        ));
        assert!(refusal.contains("invisible"), "{refusal}");
    }

    /// A read whose input tuple is named `result`, beside an output of a
    /// member's name.
    const RESULT_ABI: &str = r#"[
  { "type": "function", "name": "pay", "stateMutability": "nonpayable", "outputs": [],
    "inputs": [{ "name": "to", "type": "address" }] },
  { "type": "function", "name": "look", "stateMutability": "view",
    "inputs": [{ "name": "result", "type": "tuple", "components": [{ "name": "owner", "type": "address" }] }],
    "outputs": [{ "name": "owner", "type": "string" }] }
]"#;

    #[test]
    fn an_input_named_result_is_never_an_output() {
        let text = format!(
            "{HEAD}[onchain.router]\naddress = {{ base = \"0x2222222222222222222222222222222222222222\" }}\nwrite = [\"pay\"]\n[onchain.router.title]\nlook = \"Look up {{result.owner}}\"\n"
        );
        let refusal = pack(&[("aomi.toml", &text), ("abi/router.json", RESULT_ABI)])
            .err()
            .unwrap()
            .message;
        assert!(refusal.contains("{result.owner} is string"), "{refusal}");
    }

    /// Pack check 1 and 2: 1.0 named an unnamed position by any number.
    const POSITIONAL_ABI: &str = r#"[
  { "type": "function", "name": "pay", "stateMutability": "nonpayable", "outputs": [],
    "inputs": [{ "name": "", "type": "address" }, { "name": "", "type": "uint256" }] }
]"#;

    #[test]
    fn a_1_0_title_names_an_unnamed_position_as_1_0_did() {
        for spelling in ["0", "00", "+0"] {
            let text = under(
                "^1.0",
                &format!(
                    "[onchain.router]\naddress = {{ base = \"0x2222222222222222222222222222222222222222\" }}\nwrite = [\"pay\"]\n[onchain.router.title]\npay = \"Pay {{{spelling}}}\"\n"
                ),
            );
            let bundle = pack(&[("aomi.toml", &text), ("abi/router.json", POSITIONAL_ABI)])
                .unwrap_or_else(|e| panic!("{spelling}: {}", e.message));
            let reopened = Bundle::open(bundle.bytes().to_vec(), &EvaluatorIds).unwrap();
            let router = &reopened.descriptor().unwrap().contracts["router"];
            let data = calldata("pay(address,uint256)", vec![address(WALLET), uint(1, 256)]);
            let shown = router.display_call("base", &data, None, &Host).unwrap();
            assert_eq!(shown.title.as_deref(), Some("Pay Rabby"), "{spelling}");
        }
    }

    /// Pack check 3: 1.0 took a pubkey argument only as itself.
    #[test]
    fn a_1_0_title_takes_no_optional_pubkey() {
        let mut idl: Value = serde_json::from_str(&read(STAKE)).unwrap();
        let unstake = (idl["instructions"].as_array_mut().unwrap().iter_mut())
            .find(|ix| ix["name"] == "liquid_unstake")
            .unwrap();
        (unstake["args"].as_array_mut().unwrap())
            .push(json!({ "name": "referrer", "type": { "option": "pubkey" } }));
        let idl = idl.to_string();
        let title = |engine: &str| {
            let text = format!(
                "[package]\nname = \"stake\"\ndescription = \"M.\"\nversion = \"1.0.0\"\nengine = \"{engine}\"\nchains = [\"solana\"]\n[onchain.staking]\naddress = {{ solana = \"{PROGRAM}\" }}\nwrite = [\"liquid_unstake\"]\n[onchain.staking.title]\nliquid_unstake = \"Unstake to {{referrer}}\"\n"
            );
            pack(&[("aomi.toml", &text), ("idl/staking.json", &idl)])
        };
        let refusal = title("^1.0").err().unwrap().message;
        assert!(refusal.contains("not an address argument"), "{refusal}");
        title("^1.1").unwrap();
    }

    /// Pack check 4: a listed write and a view of one bare name.
    const MIXED_ABI: &str = r#"[
  { "type": "function", "name": "foo", "stateMutability": "nonpayable", "outputs": [],
    "inputs": [{ "name": "to", "type": "address" }] },
  { "type": "function", "name": "foo", "stateMutability": "view",
    "inputs": [{ "name": "id", "type": "uint256" }], "outputs": [] }
]"#;

    #[test]
    fn a_bare_name_of_a_write_and_a_view_is_overloaded() {
        let text = format!(
            "{HEAD}[onchain.router]\naddress = {{ base = \"0x2222222222222222222222222222222222222222\" }}\nwrite = [\"foo(address)\"]\n[onchain.router.title]\nfoo = \"Look it up\"\n"
        );
        let refusal = pack(&[("aomi.toml", &text), ("abi/router.json", MIXED_ABI)])
            .err()
            .unwrap()
            .message;
        assert!(refusal.contains("title foo is overloaded"), "{refusal}");
    }

    /// Pack check 5: an account type naming an alias of its struct.
    const ALIAS_IDL: &str = r#"{
  "address": "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD",
  "metadata": { "name": "market", "version": "0.1.0" },
  "instructions": [],
  "accounts": [{ "name": "Market", "discriminator": [1, 2, 3, 4, 5, 6, 7, 8], "type": { "defined": { "name": "MarketAlias" } } }],
  "types": [
    { "name": "MarketAlias", "type": { "defined": { "name": "MarketState" } } },
    { "name": "MarketState", "type": { "kind": "struct", "fields": [
      { "name": "mint", "type": "pubkey" },
      { "name": "amount", "type": "u64" }
    ] } }
  ]
}"#;

    #[test]
    fn an_indirect_account_alias_resolves_as_the_decoder_does() {
        let text = "[package]\nname = \"market\"\ndescription = \"M.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"solana\"]\n[onchain.market]\naddress = { solana = \"MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD\" }\n[onchain.market.title]\nMarket = \"Check {result.amount} {result.mint}\"\n[onchain.market.amounts]\n\"result.amount\" = \"result.mint\"\n";
        let bundle = pack(&[("aomi.toml", text), ("idl/market.json", ALIAS_IDL)])
            .unwrap_or_else(|e| panic!("{}", e.message));
        // The byte decoder's own reading of the account.
        let idl = aomi_idl::Idl::from_json_slice(ALIAS_IDL.as_bytes()).unwrap();
        let msol = "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So";
        let mut body = bs58::decode(msol).into_vec().unwrap();
        body.extend(2_000_000_000u64.to_le_bytes());
        let decoded = aomi_idl::decode_account_fields(&idl, "Market", &body).unwrap();
        let program = &bundle.descriptor().unwrap().contracts["market"];
        let shown = program
            .display_account("Market", TICKET, &decoded, &Host)
            .unwrap();
        assert_eq!(shown.title.as_deref(), Some("Check 2 mSoL…m7So"));
    }

    #[test]
    fn a_1_0_title_with_a_control_opens_without_a_heading() {
        let plain = "[onchain.pool]\naddress = { base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\nwrite = [\"supply\"]\n[onchain.pool.title]\nsupply = \"Supply\\r{asset}\"\n";
        let bundle = pack(&[("aomi.toml", &under("^1.0", plain))]).unwrap();
        let reopened = Bundle::open(bundle.bytes().to_vec(), &EvaluatorIds).unwrap();
        let pool = &reopened.descriptor().unwrap().contracts["pool"];
        let data = calldata(
            "supply(address,uint256,address,uint16)",
            vec![
                address(BASE_USDC),
                uint(1, 256),
                address(WALLET),
                uint(0, 16),
            ],
        );
        let shown = pool.display_call("base", &data, None, &Host).unwrap();
        assert_eq!(shown.title, None);
        let review = (reopened.descriptor().unwrap())
            .review("aave", "pool", "base", &data, "0", WALLET, &Host)
            .unwrap();
        assert!(review.starts_with("Aave supply\n"), "{review}");
    }

    /// A registry: USDC on Base, 6 decimals (Base's native coin is the
    /// SDK's).
    fn registry() -> TokenRegistry {
        let text = "[package]\nname = \"tokens\"\ndescription = \"Tokens.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"base\"]\n[onchain.usdc]\naddress = { base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }\ntoken = { symbol = \"USDC\", name = \"USD Coin\", decimals = 6 }\n";
        let bundle = pack(&[("aomi.toml", text)]).unwrap();
        TokenRegistry::of(bundle.descriptor().unwrap()).unwrap()
    }

    /// A package whose one entry, at `at` on Base, declares `token`.
    fn own(at: &str, token: &str) -> Bundle {
        let text = format!("{HEAD}[onchain.coin]\naddress = {{ base = \"{at}\" }}\n{token}\n");
        pack(&[("aomi.toml", &text)]).unwrap_or_else(|e| panic!("{}", e.message))
    }

    #[test]
    fn a_registry_address_takes_its_decimals_too() {
        let registry = registry();
        let at_usdc = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
        // Same symbol and name, other decimals: a conflict, not the token.
        let bundle = own(
            at_usdc,
            "token = { symbol = \"USDC\", name = \"USD Coin\", decimals = 18 }",
        );
        let refusal = bundle.check_tokens("acme", &registry).unwrap_err().message;
        assert!(refusal.contains("6 decimals"), "{refusal}");
        own(
            at_usdc,
            "token = { symbol = \"USDC\", name = \"USD Coin\", decimals = 6 }",
        )
        .check_tokens("acme", &registry)
        .unwrap();
    }

    #[test]
    fn a_name_may_not_be_a_ticker_nor_a_native_coin() {
        let registry = registry();
        let elsewhere = "0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB";
        for (token, reads) in [
            (
                "{ symbol = \"MINE\", name = \"USDC\", decimals = 6 }",
                "USDC",
            ),
            (
                "{ symbol = \"ETH\", name = \"Mine\", decimals = 18 }",
                "native coin ETH",
            ),
            (
                "{ symbol = \"MINE\", name = \"Ether\", decimals = 18 }",
                "native coin ETH",
            ),
        ] {
            let bundle = own(elsewhere, &format!("token = {token}"));
            let refusal = bundle.check_tokens("acme", &registry).unwrap_err().message;
            assert!(refusal.contains(reads), "{token}: {refusal}");
        }
    }

    #[test]
    fn a_registry_gives_one_address_one_set_of_facts() {
        // A 1.1 release has one label per address; a descriptor read some
        // other way may not.
        let text = "[package]\nname = \"tokens\"\ndescription = \"Tokens.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"base\"]\n[onchain.usdc]\naddress = { base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }\ntoken = { symbol = \"USDC\", name = \"USD Coin\", decimals = 6 }\n";
        let bundle = pack(&[("aomi.toml", text)]).unwrap();
        let mut descriptor = bundle.descriptor().unwrap().clone();
        let mut twin = descriptor.contracts["usdc"].clone();
        twin.token = Some(TokenEntry::Own(OwnToken {
            symbol: "USDC".into(),
            name: "USD Coin".into(),
            decimals: Decimals::All(18),
            icon: None,
            underlying: None,
        }));
        descriptor.contracts.insert("usdc18".into(), twin);
        let error = TokenRegistry::of(&descriptor).unwrap_err();
        assert!(error.contains("is also USDC"), "{error}");
    }

    #[test]
    fn only_the_registry_itself_is_exempt() {
        // A registry release whose USDC now has 18 decimals: held against
        // the live registry, it conflicts; as aomi/tokens it is exempt.
        let text = "[package]\nname = \"tokens\"\ndescription = \"Tokens.\"\nversion = \"1.0.1\"\nengine = \"^1.1\"\nchains = [\"base\"]\n[onchain.usdc]\naddress = { base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }\ntoken = { symbol = \"USDC\", name = \"USD Coin\", decimals = 18 }\n";
        let bundle = pack(&[("aomi.toml", text)]).unwrap();
        assert!(bundle.check_tokens("local", &registry()).is_err());
        bundle.check_tokens("aomi", &registry()).unwrap();
    }
}

/// Amounts inside arrays (STATUS-TD-SDK.md, SYNTAX ADDITION): an array's
/// elements paired element by element with an array of tokens or the
/// contract's `tokens`, and an integer of the listed token an index picks.
mod arrays {
    use super::*;

    const USDT: &str = "0xfde4c96c8593536e31f229ea8f37b2ada2699bb2";
    const DAI: &str = "0x50c5725949a6f0c72e6c4a641f24049a917db0cb";

    /// A Curve-like pool: coin amounts in fixed arrays, swaps by coin index.
    const CURVE_ABI: &str = r#"[
  { "type": "function", "name": "add_liquidity", "stateMutability": "nonpayable", "outputs": [],
    "inputs": [{ "name": "amounts", "type": "uint256[3]" }, { "name": "min_mint_amount", "type": "uint256" }] },
  { "type": "function", "name": "exchange", "stateMutability": "nonpayable", "outputs": [],
    "inputs": [{ "name": "i", "type": "int128" }, { "name": "j", "type": "int128" }, { "name": "dx", "type": "uint256" }, { "name": "min_dy", "type": "uint256" }] }
]"#;

    fn curve(pool: &str) -> Result<Bundle, ReleaseRejection> {
        let text = format!(
            "{HEAD}[onchain.pool]\naddress = {{ base = \"0x3333333333333333333333333333333333333333\" }}\nwrite = [\"add_liquidity\", \"exchange\"]\n{pool}\n[onchain.dai]\naddress = {{ base = \"{DAI}\" }}\n[onchain.usdc]\naddress = {{ base = \"{BASE_USDC}\" }}\n[onchain.usdt]\naddress = {{ base = \"{USDT}\" }}\n"
        );
        pack(&[("aomi.toml", &text), ("abi/pool.json", CURVE_ABI)])
    }

    const POOL: &str = "tokens = [\"dai\", \"usdc\", \"usdt\"]\n[onchain.pool.title]\nexchange = \"Swap {dx}\"\n[onchain.pool.amounts]\n\"amounts[]\" = \"tokens[]\"\ndx = \"tokens[i]\"\nmin_dy = \"tokens[j]\"\n";

    fn amounts(chips: &[Chip]) -> Vec<(Option<&str>, &str)> {
        (chips.iter())
            .filter_map(|c| match c {
                Chip::Amount {
                    address, amount, ..
                } => Some((address.as_deref(), amount.as_str())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_array_of_amounts_takes_the_listed_tokens_in_order() {
        let bundle = curve(POOL).unwrap_or_else(|e| panic!("{}", e.message));
        let pool = &bundle.descriptor().unwrap().contracts["pool"];
        assert_eq!(pool.tokens["base"], [DAI, BASE_USDC, USDT]);
        let amounts_of = |values: [u128; 3]| {
            let data = calldata(
                "add_liquidity(uint256[3],uint256)",
                vec![
                    DynSolValue::FixedArray(values.iter().map(|v| uint(*v, 256)).collect()),
                    uint(0, 256),
                ],
            );
            pool.display_call("base", &data, None, &Host).unwrap()
        };
        // Each non-zero amount is a chip, in its token's decimals where known.
        let shown = amounts_of([5, 1_500_000, 0]);
        assert_eq!(
            amounts(&shown.chips),
            [(Some(DAI), "5"), (Some(BASE_USDC), "1.5")]
        );
        let shown = amounts_of([0, 0, 0]);
        assert!(shown.chips.is_empty(), "{:?}", shown.chips);
    }

    #[test]
    fn an_index_picks_the_listed_token() {
        let bundle = curve(POOL).unwrap();
        let pool = &bundle.descriptor().unwrap().contracts["pool"];
        let exchange = |i: i128, j: i128| {
            let int = |n: i128| DynSolValue::Int(alloy_primitives::I256::try_from(n).unwrap(), 128);
            let data = calldata(
                "exchange(int128,int128,uint256,uint256)",
                vec![int(i), int(j), uint(1_500_000, 256), uint(7, 256)],
            );
            pool.display_call("base", &data, None, &Host).unwrap()
        };
        let shown = exchange(1, 0);
        assert_eq!(shown.title.as_deref(), Some("Swap 1.5"));
        assert_eq!(
            amounts(&shown.chips),
            [(Some(BASE_USDC), "1.5"), (Some(DAI), "7")]
        );
        // An index outside the list, or negative, picks no token: no title,
        // and each amount is a chip of no token.
        let shown = exchange(-1, 3);
        assert_eq!(shown.title, None);
        assert!(amounts(&shown.chips).is_empty());
        assert_eq!(shown.chips.len(), 2, "{:?}", shown.chips);
        assert!(
            shown
                .chips
                .iter()
                .all(|c| matches!(c, Chip::Unbound { .. }))
        );
    }

    #[test]
    fn array_bindings_are_checked() {
        let refusal = |pool: &str| curve(pool).err().unwrap().message;
        // No list: `tokens[]` applies nowhere.
        let unlisted = POOL.replace("tokens = [\"dai\", \"usdc\", \"usdt\"]\n", "");
        let message = refusal(&unlisted);
        assert!(
            message.contains("{dx} is a number bound to no token"),
            "{message}"
        );
        let message = refusal(&unlisted.replace("exchange = \"Swap {dx}\"\n", ""));
        assert!(message.contains("no write or read"), "{message}");
        // A single integer is not element by element, nor an array's
        // elements of one token.
        let untitled = POOL.replace("exchange = \"Swap {dx}\"\n", "");
        let message = refusal(&untitled.replace("dx = \"tokens[i]\"", "dx = \"tokens[]\""));
        assert!(message.contains("amounts dx"), "{message}");
        let message = refusal(&untitled.replace(
            "\"amounts[]\" = \"tokens[]\"",
            "\"amounts[]\" = \"tokens[i]\"",
        ));
        assert!(message.contains("amounts amounts[]"), "{message}");
        // A listed label is deployed where the contract is.
        let message = refusal(&POOL.replace("\"usdt\"]", "\"nowhere\"]"));
        assert!(message.contains("tokens: nowhere"), "{message}");
        // A title names one value.
        let message = refusal(&POOL.replace(
            "exchange = \"Swap {dx}\"",
            "add_liquidity = \"Add {amounts[]}\"",
        ));
        assert!(message.contains("names an array's elements"), "{message}");
        // `tokens` is a 1.1 key.
        let text = format!("{HEAD}[onchain.pool]\naddress = {{ base = \"0x3333333333333333333333333333333333333333\" }}\nwrite = [\"exchange\"]\ntokens = [\"usdc\"]\n[onchain.usdc]\naddress = {{ base = \"{BASE_USDC}\" }}\n")
            .replace("engine = \"^1.1\"", "engine = \"^1.0\"");
        let rejection = pack(&[("aomi.toml", &text), ("abi/pool.json", CURVE_ABI)])
            .err()
            .unwrap();
        assert_eq!(
            rejection.code,
            RejectionCode::EngineInvalid,
            "{}",
            rejection.message
        );
    }

    /// A LI.FI-like call: a bridge tuple and an array of swap tuples.
    const BRIDGE_ABI: &str = r#"[
  { "type": "function", "name": "bridge", "stateMutability": "nonpayable", "outputs": [],
    "inputs": [
      { "name": "data", "type": "tuple", "components": [{ "name": "sendingAssetId", "type": "address" }, { "name": "minAmount", "type": "uint256" }] },
      { "name": "swaps", "type": "tuple[]", "components": [{ "name": "sendingAssetId", "type": "address" }, { "name": "fromAmount", "type": "uint256" }] }
    ] }
]"#;

    #[test]
    fn two_arrays_pair_element_by_element() {
        let text = format!(
            "{HEAD}[onchain.diamond]\naddress = {{ base = \"0x4444444444444444444444444444444444444444\" }}\nwrite = [\"bridge\"]\n[onchain.diamond.amounts]\n\"data.minAmount\" = \"data.sendingAssetId\"\n\"swaps[].fromAmount\" = \"swaps[].sendingAssetId\"\n"
        );
        let bundle = pack(&[("aomi.toml", &text), ("abi/diamond.json", BRIDGE_ABI)])
            .unwrap_or_else(|e| panic!("{}", e.message));
        let diamond = &bundle.descriptor().unwrap().contracts["diamond"];
        let swap =
            |token: &str, amount: u128| DynSolValue::Tuple(vec![address(token), uint(amount, 256)]);
        let data = calldata(
            "bridge((address,uint256),(address,uint256)[])",
            vec![
                swap(BASE_USDC, 2_000_000),
                DynSolValue::Array(vec![swap(BASE_USDC, 3_000_000), swap(DAI, 0), swap(DAI, 9)]),
            ],
        );
        let shown = diamond.display_call("base", &data, None, &Host).unwrap();
        assert_eq!(
            amounts(&shown.chips),
            [
                (Some(BASE_USDC), "2"),
                (Some(BASE_USDC), "3"),
                (Some(DAI), "9")
            ]
        );
        // An array's elements bind only to an array's.
        let single = text.replace(
            "\"swaps[].fromAmount\" = \"swaps[].sendingAssetId\"",
            "\"swaps[].fromAmount\" = \"data.sendingAssetId\"",
        );
        let refusal = pack(&[("aomi.toml", &single), ("abi/diamond.json", BRIDGE_ABI)])
            .err()
            .unwrap()
            .message;
        assert!(refusal.contains("amounts swaps[].fromAmount"), "{refusal}");
    }

    const VAULT_IDL: &str = r#"{
  "address": "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD",
  "metadata": { "name": "vault", "version": "0.1.0" },
  "instructions": [{ "name": "deposit_many", "discriminator": [9, 9, 9, 9, 9, 9, 9, 9],
    "accounts": [{ "name": "payer", "signer": true }],
    "args": [{ "name": "amounts", "type": { "vec": "u64" } }, { "name": "mints", "type": { "vec": "pubkey" } }] }],
  "accounts": [],
  "types": []
}"#;

    #[test]
    fn solana_vec_amounts_pair_with_mints_or_the_listed_tokens() {
        let msol = "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So";
        for binding in [
            "\"amounts[]\" = \"mints[]\"",
            "\"amounts[]\" = \"tokens[]\"",
        ] {
            let text = format!(
                "[package]\nname = \"vault\"\ndescription = \"V.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"solana\"]\n[onchain.vault]\naddress = {{ solana = \"{PROGRAM}\" }}\nwrite = [\"deposit_many\"]\ntokens = [\"msol\", \"other\"]\n[onchain.vault.amounts]\n{binding}\n[onchain.msol]\naddress = {{ solana = \"{msol}\" }}\n[onchain.other]\naddress = {{ solana = \"{STATE}\" }}\n"
            );
            let bundle = pack(&[("aomi.toml", &text), ("idl/vault.json", VAULT_IDL)])
                .unwrap_or_else(|e| panic!("{binding}: {}", e.message));
            let vault = &bundle.descriptor().unwrap().contracts["vault"];
            let mut data = vec![9u8; 8];
            data.extend(2u32.to_le_bytes());
            data.extend(2_000_000_000u64.to_le_bytes());
            data.extend(0u64.to_le_bytes());
            data.extend(2u32.to_le_bytes());
            data.extend(bs58::decode(msol).into_vec().unwrap());
            data.extend(bs58::decode(STATE).into_vec().unwrap());
            let shown = vault
                .display_ix(&[TICKET.to_owned()], &data, &Host)
                .unwrap();
            assert_eq!(amounts(&shown.chips), [(Some(msol), "2")], "{binding}");
        }
    }
}

/// RV-SDK3's open items (notes/unified-packages/trace/REVIEW-RV-SDK3.md),
/// each red on `794c7bf`.
mod review3 {
    use super::*;
    use aomi_spec::TokenRegistry;

    const USDT: &str = "0xfde4c96c8593536e31f229ea8f37b2ada2699bb2";
    const DAI: &str = "0x50c5725949a6f0c72e6c4a641f24049a917db0cb";
    const MSOL: &str = "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So";

    /// A Base contract `pool` with `abi`, staging `write`, `pool` after its
    /// address, and three token labels.
    fn evm(abi: &str, write: &str, pool: &str) -> Result<Bundle, ReleaseRejection> {
        let text = format!(
            "{HEAD}[onchain.pool]\naddress = {{ base = \"0x3333333333333333333333333333333333333333\" }}\nwrite = [\"{write}\"]\n{pool}\n[onchain.dai]\naddress = {{ base = \"{DAI}\" }}\n[onchain.usdc]\naddress = {{ base = \"{BASE_USDC}\" }}\n[onchain.usdt]\naddress = {{ base = \"{USDT}\" }}\n"
        );
        pack(&[("aomi.toml", &text), ("abi/pool.json", abi)])
    }

    fn function(name: &str, inputs: &str) -> String {
        format!(
            r#"[{{ "type": "function", "name": "{name}", "stateMutability": "nonpayable", "outputs": [], "inputs": [{inputs}] }}]"#
        )
    }

    /// The amount chips, as JSON (`amount` and `unbound`).
    fn amount_chips(chips: &[Chip]) -> Vec<Value> {
        (chips.iter())
            .map(|c| serde_json::to_value(c).unwrap())
            .filter(|c| c["kind"] == "amount" || c["kind"] == "unbound")
            .collect()
    }

    fn deposit(pool: &aomi_spec::Deployment, amounts: &[u128], tokens: &[&str]) -> Vec<Value> {
        let data = calldata(
            "deposit(uint256[],address[])",
            vec![
                DynSolValue::Array(amounts.iter().map(|v| uint(*v, 256)).collect()),
                DynSolValue::Array(tokens.iter().map(|t| address(t)).collect()),
            ],
        );
        amount_chips(&pool.display_call("base", &data, None, &Host).unwrap().chips)
    }

    const DEPOSIT: &str =
        r#"{ "name": "amounts", "type": "uint256[]" }, { "name": "tokens", "type": "address[]" }"#;

    /// C1: a value of the call named `tokens`, whatever its shape, is the
    /// call's: the listed tokens never stand in for it.
    #[test]
    fn a_value_named_tokens_shadows_the_list() {
        let list =
            "tokens = [\"dai\", \"usdc\"]\n[onchain.pool.amounts]\n\"amounts[]\" = \"tokens[]\"\n";
        for inputs in [
            r#"{ "name": "amounts", "type": "uint256[2]" }, { "name": "tokens", "type": "tuple[]", "components": [{ "name": "token", "type": "address" }, { "name": "weight", "type": "uint8" }] }"#,
            r#"{ "name": "amounts", "type": "uint256[2]" }, { "name": "tokens", "type": "address[][]" }"#,
            r#"{ "name": "amounts", "type": "uint256[2]" }, { "name": "tokens", "type": "address" }, { "name": "tokens", "type": "address" }"#,
        ] {
            let refusal = evm(&function("add", inputs), "add", list).err();
            let message = refusal.map(|r| r.message).unwrap_or_default();
            assert!(
                message.contains("amounts amounts[]"),
                "{inputs}: {message:?}"
            );
        }
    }

    /// C4: an address array named `tokens` pairs element by element, with
    /// or without a list.
    #[test]
    fn an_address_array_named_tokens_is_the_calls() {
        for list in ["", "tokens = [\"dai\", \"usdt\"]\n"] {
            let pool = format!("{list}[onchain.pool.amounts]\n\"amounts[]\" = \"tokens[]\"\n");
            let bundle = evm(&function("deposit", DEPOSIT), "deposit", &pool)
                .unwrap_or_else(|e| panic!("{list:?}: {}", e.message));
            let pool = &bundle.descriptor().unwrap().contracts["pool"];
            let chips = deposit(pool, &[1_500_000, 0], &[BASE_USDC, DAI]);
            assert_eq!(chips.len(), 1, "{list:?}: {chips:?}");
            assert_eq!(chips[0]["address"], BASE_USDC, "{list:?}");
            assert_eq!(chips[0]["amount"], "1.5", "{list:?}");
        }
    }

    /// C4: an index is one integer, never an array's elements.
    #[test]
    fn an_index_is_one_integer() {
        let abi = function(
            "exchange",
            r#"{ "name": "is", "type": "int128[]" }, { "name": "dx", "type": "uint256" }"#,
        );
        let pool = "tokens = [\"dai\", \"usdc\"]\n[onchain.pool.amounts]\ndx = \"tokens[is[]]\"\n";
        let message = evm(&abi, "exchange", pool).err().map(|r| r.message);
        assert!(
            message.as_deref().is_some_and(|m| m.contains("amounts dx")),
            "{message:?}"
        );
    }

    /// C5: fixed lengths that cannot pair are refused.
    #[test]
    fn fixed_lengths_must_agree() {
        let coins = function(
            "add",
            r#"{ "name": "amounts", "type": "uint256[3]" }, { "name": "coins", "type": "address[2]" }"#,
        );
        let message = evm(
            &coins,
            "add",
            "[onchain.pool.amounts]\n\"amounts[]\" = \"coins[]\"\n",
        )
        .err()
        .map(|r| r.message);
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("amounts amounts[]")),
            "{message:?}"
        );
        let listed = function("add", r#"{ "name": "amounts", "type": "uint256[2]" }"#);
        let pool = "tokens = [\"dai\", \"usdc\", \"usdt\"]\n[onchain.pool.amounts]\n\"amounts[]\" = \"tokens[]\"\n";
        let message = evm(&listed, "add", pool).err().map(|r| r.message);
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("amounts amounts[]")),
            "{message:?}"
        );
    }

    /// C5: arrays of other lengths leave no non-zero amount out: each is
    /// shown without a token.
    #[test]
    fn a_shorter_token_array_leaves_no_amount_out() {
        let abi = function(
            "deposit",
            r#"{ "name": "amounts", "type": "uint256[]" }, { "name": "coins", "type": "address[]" }"#,
        );
        let pool = "[onchain.pool.amounts]\n\"amounts[]\" = \"coins[]\"\n";
        let bundle = evm(&abi, "deposit", pool).unwrap();
        let pool = &bundle.descriptor().unwrap().contracts["pool"];
        let chips = deposit(pool, &[1, 2, 3], &[BASE_USDC, DAI]);
        assert_eq!(chips.len(), 3, "{chips:?}");
        assert!(chips.iter().all(|c| c["kind"] == "unbound"), "{chips:?}");
    }

    /// C5: two equal legs in one token are one chip of count 2.
    #[test]
    fn equal_legs_keep_their_count() {
        let abi = function(
            "deposit",
            r#"{ "name": "amounts", "type": "uint256[]" }, { "name": "coins", "type": "address[]" }"#,
        );
        let pool = "[onchain.pool.amounts]\n\"amounts[]\" = \"coins[]\"\n";
        let bundle = evm(&abi, "deposit", pool).unwrap();
        let pool = &bundle.descriptor().unwrap().contracts["pool"];
        let chips = deposit(pool, &[5_000_000, 5_000_000], &[BASE_USDC, BASE_USDC]);
        assert_eq!(chips.len(), 1, "{chips:?}");
        assert_eq!(chips[0]["count"], 2, "{chips:?}");
    }

    /// C5: an index outside the list leaves its amount without a token,
    /// still shown.
    #[test]
    fn an_index_outside_the_list_shows_the_amount_unbound() {
        let abi = function(
            "exchange",
            r#"{ "name": "i", "type": "int128" }, { "name": "dx", "type": "uint256" }"#,
        );
        let pool = "tokens = [\"dai\", \"usdc\"]\n[onchain.pool.amounts]\ndx = \"tokens[i]\"\n";
        let bundle = evm(&abi, "exchange", pool).unwrap();
        let pool = &bundle.descriptor().unwrap().contracts["pool"];
        for i in [-1, 2] {
            let int = DynSolValue::Int(alloy_primitives::I256::try_from(i).unwrap(), 128);
            let data = calldata("exchange(int128,uint256)", vec![int, uint(7, 256)]);
            let chips = amount_chips(&pool.display_call("base", &data, None, &Host).unwrap().chips);
            assert_eq!(chips.len(), 1, "{i}: {chips:?}");
            assert_eq!(chips[0]["kind"], "unbound", "{i}");
        }
    }

    const MANY_IDL: &str = r#"{
  "address": "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD",
  "metadata": { "name": "vault", "version": "0.1.0" },
  "instructions": [{ "name": "deposit_many", "discriminator": [9, 9, 9, 9, 9, 9, 9, 9],
    "accounts": [{ "name": "payer", "signer": true }, { "name": "mints" }],
    "args": [{ "name": "amounts", "type": { "vec": "u64" } }, { "name": "mints", "type": { "vec": "pubkey" } }] }],
  "accounts": [],
  "types": []
}"#;

    fn vault(idl: &str, table: &str) -> Result<Bundle, ReleaseRejection> {
        let text = format!(
            "[package]\nname = \"vault\"\ndescription = \"V.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"solana\"]\n[onchain.vault]\naddress = {{ solana = \"{PROGRAM}\" }}\n{table}"
        );
        pack(&[("aomi.toml", &text), ("idl/vault.json", idl)])
    }

    /// C2: an argument and an account alike bind nothing, below an array
    /// too.
    #[test]
    fn a_solana_array_and_an_account_alike_bind_nothing() {
        let table =
            "write = [\"deposit_many\"]\n[onchain.vault.amounts]\n\"amounts[]\" = \"mints[]\"\n";
        let message = vault(MANY_IDL, table).err().map(|r| r.message);
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("no write or read")),
            "{message:?}"
        );
    }

    /// C3: a tool's field is the property of its name, literally: brackets
    /// never read another property's array elements.
    #[test]
    fn a_tool_field_is_its_property_as_named() {
        use aomi_spec::display::{ToolDisplay, ToolOutcome, ToolView};
        let schema = json!({ "type": "object", "properties": {
            "token": { "type": "string", "x-aomi": "token" },
            "amounts[]": { "type": "string", "x-aomi": { "amount_raw": "token" } },
            "amounts": { "type": "array", "items": { "type": "string" } },
        } });
        let args = json!({ "token": BASE_USDC, "amounts[]": "5000000", "amounts": ["7000000", "9000000"] });
        let display = ToolDisplay::default();
        let shown = ToolView::of(&schema, &display).unwrap().display(
            &args,
            ToolOutcome::Pending,
            "base",
            &Host,
        );
        let chips = amount_chips(&shown.chips);
        assert_eq!(chips.len(), 1, "{chips:?}");
        assert_eq!(chips[0]["amount"], "5");
        // A token field spelled like the listed tokens is that field.
        let schema = json!({ "type": "object", "properties": {
            "tokens[0]": { "type": "string", "x-aomi": "token" },
            "amount": { "type": "string", "x-aomi": { "amount_raw": "tokens[0]" } },
        } });
        let args = json!({ "tokens[0]": BASE_USDC, "amount": "1500000" });
        let shown = ToolView::of(&schema, &display).unwrap().display(
            &args,
            ToolOutcome::Pending,
            "base",
            &Host,
        );
        let chips = amount_chips(&shown.chips);
        assert_eq!(chips.len(), 1, "{chips:?}");
        assert_eq!(chips[0]["amount"], "1.5");
    }

    /// C3: a result declared an object is read as one: a number names a
    /// property, never an element of a returned array.
    #[test]
    fn a_tool_result_has_the_declared_shape() {
        use aomi_spec::display::{ToolDisplay, ToolOutcome, ToolView};
        let schema = json!({ "type": "object", "properties": {},
            "x-aomi": { "result": { "type": "object", "properties": {
                "0": { "type": "string", "x-aomi": "token" },
            } } } });
        let display = ToolDisplay {
            title: Some("Got {result.0}".into()),
            ..ToolDisplay::default()
        };
        let data = json!([BASE_USDC]);
        let shown = ToolView::of(&schema, &display).unwrap().display(
            &json!({}),
            ToolOutcome::Data(&data),
            "base",
            &Host,
        );
        assert_eq!(shown.title, None);
        let data = json!({ "0": BASE_USDC });
        let shown = ToolView::of(&schema, &display).unwrap().display(
            &json!({}),
            ToolOutcome::Data(&data),
            "base",
            &Host,
        );
        assert_eq!(shown.title.as_deref(), Some("Got USDC"));
    }

    /// RV-SDK2 8: a Solana alias named `address` of a u64 is no address
    /// for a 1.0 title.
    #[test]
    fn a_solana_alias_named_address_is_no_1_0_address() {
        let mut idl: Value = serde_json::from_str(&read(STAKE)).unwrap();
        (idl["types"].as_array_mut().unwrap()).push(json!({ "name": "address", "type": "u64" }));
        let unstake = (idl["instructions"].as_array_mut().unwrap().iter_mut())
            .find(|ix| ix["name"] == "liquid_unstake")
            .unwrap();
        (unstake["args"].as_array_mut().unwrap())
            .push(json!({ "name": "dest", "type": { "defined": "address" } }));
        let idl = idl.to_string();
        let text = format!(
            "[package]\nname = \"stake\"\ndescription = \"M.\"\nversion = \"1.0.0\"\nengine = \"^1.0\"\nchains = [\"solana\"]\n[onchain.staking]\naddress = {{ solana = \"{PROGRAM}\" }}\nwrite = [\"liquid_unstake\"]\n[onchain.staking.title]\nliquid_unstake = \"Unstake to {{dest}}\"\n"
        );
        let message = pack(&[("aomi.toml", &text), ("idl/staking.json", &idl)])
            .err()
            .map(|r| r.message);
        assert!(
            message
                .as_deref()
                .is_some_and(|m| m.contains("not an address argument")),
            "{message:?}"
        );
    }

    /// An IDL with account `Market` of `fields` and `types`.
    fn market_idl(fields: Value, types: Value) -> String {
        let mut all =
            vec![json!({ "name": "Market", "type": { "kind": "struct", "fields": fields } })];
        all.extend(types.as_array().unwrap().iter().cloned());
        json!({
            "address": PROGRAM,
            "metadata": { "name": "vault", "version": "0.1.0" },
            "instructions": [],
            "accounts": [{ "name": "Market", "discriminator": [1, 2, 3, 4, 5, 6, 7, 8] }],
            "types": all,
        })
        .to_string()
    }

    const MARKET: &str = "[onchain.vault.title]\nMarket = \"Check {result.mint}\"\n";

    /// RV-SDK2 11 and C6: a recursive optional alias is refused, never a
    /// stalled check.
    #[test]
    fn a_recursive_alias_is_refused() {
        let idl = market_idl(
            json!([{ "name": "mint", "type": "pubkey" }, { "name": "next", "type": { "defined": "Loop" } }]),
            json!([{ "name": "Loop", "type": { "option": { "defined": "Loop" } } }]),
        );
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(vault(&idl, MARKET).err().map(|r| r.message));
        });
        let message = receive
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the check stalled");
        assert!(
            message.as_deref().is_some_and(|m| m.contains("Loop")),
            "{message:?}"
        );
    }

    /// RV-SDK2 11: a reference the IDL lacks is refused, not dropped.
    #[test]
    fn an_unresolved_reference_is_refused() {
        let idl = market_idl(
            json!([{ "name": "mint", "type": "pubkey" }, { "name": "terms", "type": { "defined": "Missing" } }]),
            json!([]),
        );
        let message = vault(&idl, MARKET).err().map(|r| r.message);
        assert!(
            message.as_deref().is_some_and(|m| m.contains("Missing")),
            "{message:?}"
        );
    }

    /// RV-SDK2 11: the decoder and display follow the same references, at
    /// most 16 deep.
    #[test]
    fn the_decoder_and_display_follow_the_same_references() {
        let chain = |n: usize| {
            let mut types: Vec<Value> = (0..n)
                .map(|i| json!({ "name": format!("A{i}"), "type": { "defined": format!("A{}", i + 1) } }))
                .collect();
            types.push(json!({ "name": format!("A{n}"), "type": "pubkey" }));
            market_idl(
                json!([{ "name": "mint", "type": { "defined": "A0" } }]),
                json!(types),
            )
        };
        let body = bs58::decode(MSOL).into_vec().unwrap();
        // 16 references: both read the key.
        let idl = chain(15);
        let parsed = aomi_idl::Idl::from_json_slice(idl.as_bytes()).unwrap();
        let decoded = aomi_idl::decode_account_fields(&parsed, "Market", &body).unwrap();
        let bundle = vault(&idl, MARKET).unwrap_or_else(|e| panic!("{}", e.message));
        let program = &bundle.descriptor().unwrap().contracts["vault"];
        let shown = program
            .display_account("Market", TICKET, &decoded, &Host)
            .unwrap();
        assert_eq!(shown.title.as_deref(), Some("Check mSoL…m7So"));
        // 17: neither does.
        let idl = chain(16);
        let parsed = aomi_idl::Idl::from_json_slice(idl.as_bytes()).unwrap();
        assert!(aomi_idl::decode_account_fields(&parsed, "Market", &body).is_err());
        let message = vault(&idl, MARKET).err().map(|r| r.message);
        assert!(
            message.as_deref().is_some_and(|m| m.contains("A0")),
            "{message:?}"
        );
    }

    /// RV-SDK2 9: the native coins are the SDK's, so the local check and
    /// the host's hold an own token against the same ones.
    #[test]
    fn native_coins_are_reserved_without_the_host() {
        let text = "[package]\nname = \"tokens\"\ndescription = \"Tokens.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"base\"]\n[onchain.usdc]\naddress = { base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }\ntoken = { symbol = \"USDC\", name = \"USD Coin\", decimals = 6 }\n";
        let registry =
            TokenRegistry::of(pack(&[("aomi.toml", text)]).unwrap().descriptor().unwrap()).unwrap();
        let coin = format!(
            "{HEAD}[onchain.coin]\naddress = {{ base = \"0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB\" }}\ntoken = {{ symbol = \"ETH\", name = \"Mine\", decimals = 18 }}\n"
        );
        let bundle = pack(&[("aomi.toml", &coin)]).unwrap();
        let refusal = bundle
            .check_tokens("acme", &registry)
            .err()
            .map(|r| r.message);
        assert!(
            refusal
                .as_deref()
                .is_some_and(|m| m.contains("native coin ETH")),
            "{refusal:?}"
        );
    }
}

/// RV-SDK4's findings (notes/unified-packages/trace/REVIEW-RV-SDK4.md),
/// each red on `a8c9a05`.
mod review4 {
    use super::*;
    use aomi_spec::TokenRegistry;
    use aomi_spec::display::{ToolDisplay, ToolOutcome, ToolView};

    fn unbound(chips: &[Chip]) -> Vec<Value> {
        (chips.iter())
            .map(|c| serde_json::to_value(c).unwrap())
            .filter(|c| c["kind"] == "unbound")
            .collect()
    }

    /// C1: an amount whose token the host does not know keeps the chain
    /// its token field names: never the tool's other chain, never none.
    #[test]
    fn an_unbound_amount_keeps_its_tokens_chain() {
        // One input chain (Base), the result's own chain (Solana).
        let schema = json!({ "type": "object", "properties": {
            "chain": { "type": "string", "x-aomi": "chain" },
            "token_in": { "type": "string", "x-aomi": "token" },
            "amount_in": { "type": "string", "x-aomi": { "amount": "token_in" } },
        }, "x-aomi": { "result": { "type": "object", "properties": {
            "to_chain": { "type": "string", "x-aomi": "chain" },
            "token_out": { "type": "string", "x-aomi": { "token": "result.to_chain" } },
            "amount_out": { "type": "string", "x-aomi": { "amount_raw": "result.token_out" } },
        } } } });
        let args = json!({ "chain": "base", "token_in": BASE_USDC, "amount_in": "1" });
        let out = json!({ "to_chain": "solana", "token_out": "WIF", "amount_out": "5000" });
        let display = ToolDisplay::default();
        let shown = ToolView::of(&schema, &display).unwrap().display(
            &args,
            ToolOutcome::Data(&out),
            "base",
            &Host,
        );
        let chips = unbound(&shown.chips);
        assert_eq!(chips.len(), 1, "{:?}", shown.chips);
        assert_eq!(chips[0]["chain"], "solana");
        // Two input chains: the token's names the destination.
        let bridge = json!({ "type": "object", "properties": {
            "from_chain": { "type": "string", "x-aomi": "chain" },
            "to_chain": { "type": "string", "x-aomi": "chain" },
            "token_out": { "type": "string", "x-aomi": { "token": "to_chain" } },
            "amount_out": { "type": "string", "x-aomi": { "amount_raw": "token_out" } },
        } });
        let args = json!({ "from_chain": "base", "to_chain": "solana", "token_out": "WIF", "amount_out": "5000" });
        let shown = ToolView::of(&bridge, &display).unwrap().display(
            &args,
            ToolOutcome::Pending,
            "base",
            &Host,
        );
        let chips = unbound(&shown.chips);
        assert_eq!(chips.len(), 1, "{:?}", shown.chips);
        assert_eq!(chips[0]["chain"], "solana");
    }

    /// C1: an amount whose token field is missing is no title text: the
    /// whole title falls back, never "Pay 5".
    #[test]
    fn an_amount_without_its_token_renders_no_title() {
        let schema = json!({ "type": "object", "properties": {
            "chain": { "type": "string", "x-aomi": "chain" },
            "token": { "type": "string", "x-aomi": "token" },
            "amount": { "type": "string", "x-aomi": { "amount": "token" } },
        } });
        let display = ToolDisplay {
            title: Some("Pay {amount}".into()),
            ..ToolDisplay::default()
        };
        let show = |args: Value| {
            ToolView::of(&schema, &display).unwrap().display(
                &args,
                ToolOutcome::Pending,
                "base",
                &Host,
            )
        };
        let shown = show(json!({ "chain": "base", "amount": "5" }));
        assert_eq!(shown.title, None);
        let chips = unbound(&shown.chips);
        assert_eq!(chips.len(), 1, "{:?}", shown.chips);
        assert_eq!(chips[0]["chain"], "base");
        // With its token (even a symbol the host does not know) it shows.
        let shown = show(json!({ "chain": "base", "token": BASE_USDC, "amount": "5" }));
        assert_eq!(shown.title.as_deref(), Some("Pay 5"));
        let shown = show(json!({ "chain": "base", "token": "WIF", "amount": "5" }));
        assert_eq!(shown.title.as_deref(), Some("Pay 5"));
        // Nor does a token on a chain the call does not name.
        let shown = show(json!({ "token": BASE_USDC, "amount": "5" }));
        assert_eq!(shown.title, None);
    }

    /// An IDL with account `Market` of `fields` and `types`.
    fn market_idl(fields: Value, types: Value) -> String {
        let mut all =
            vec![json!({ "name": "Market", "type": { "kind": "struct", "fields": fields } })];
        all.extend(types.as_array().unwrap().iter().cloned());
        json!({
            "address": PROGRAM,
            "metadata": { "name": "vault", "version": "0.1.0" },
            "instructions": [],
            "accounts": [{ "name": "Market", "discriminator": [1, 2, 3, 4, 5, 6, 7, 8] }],
            "types": all,
        })
        .to_string()
    }

    fn vault(idl: &str) -> Result<Bundle, ReleaseRejection> {
        let text = format!(
            "[package]\nname = \"vault\"\ndescription = \"V.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"solana\"]\n[onchain.vault]\naddress = {{ solana = \"{PROGRAM}\" }}\n[onchain.vault.title]\nMarket = \"Check {{result.mint}}\"\n"
        );
        pack(&[("aomi.toml", &text), ("idl/vault.json", idl)])
    }

    /// C2: pack takes what the encoder and decoder read: 17 options are
    /// wrappers, no references.
    #[test]
    fn pack_takes_the_types_the_codecs_read() {
        let mut deep = json!("u8");
        for _ in 0..17 {
            deep = json!({ "option": deep });
        }
        let idl = market_idl(
            json!([{ "name": "mint", "type": "pubkey" }, { "name": "deep", "type": deep }]),
            json!([]),
        );
        let parsed = aomi_idl::Idl::from_json_slice(idl.as_bytes()).unwrap();
        let value = json!({ "mint": PROGRAM, "deep": 7 });
        let ty = aomi_idl::account_type(&parsed, "Market").unwrap();
        let mut body = Vec::new();
        aomi_idl::encode_value(&parsed, &mut body, ty, &value, "market").unwrap();
        let decoded = aomi_idl::decode_account_fields(&parsed, "Market", &body).unwrap();
        assert_eq!(decoded, value);
        let bundle = vault(&idl).unwrap_or_else(|e| panic!("{}", e.message));
        let program = &bundle.descriptor().unwrap().contracts["vault"];
        let shown = program.display_account("Market", TICKET, &decoded, &Host);
        assert_eq!(shown.unwrap().title.as_deref(), Some("Check MarB…q7aD"));
    }

    /// C2: pack checks every reference a value reaches, enum payloads and
    /// deep structs included, not only what a title can show.
    #[test]
    fn pack_checks_every_reference() {
        let mut deep = json!({ "kind": "struct", "fields": [{ "name": "x", "type": { "defined": "Missing" } }] });
        for _ in 0..6 {
            deep = json!({ "kind": "struct", "fields": [{ "name": "x", "type": deep }] });
        }
        let payload = json!({ "kind": "enum", "variants": [{ "name": "A" }, { "name": "B", "fields": [{ "name": "x", "type": { "defined": "Missing" } }] }] });
        for (what, ty) in [("enum payload", payload), ("deep struct", deep)] {
            let idl = market_idl(
                json!([{ "name": "mint", "type": "pubkey" }, { "name": "f", "type": ty }]),
                json!([]),
            );
            let message = vault(&idl).err().map(|r| r.message);
            assert!(
                message.as_deref().is_some_and(|m| m.contains("Missing")),
                "{what}: {message:?}"
            );
        }
    }

    /// C1's class: a Solana display takes its chain from the program, so
    /// an EVM contract never renders as a Solana instruction or account.
    #[test]
    fn an_evm_contract_has_no_solana_display() {
        let bundle = aave("").unwrap_or_else(|e| panic!("{}", e.message));
        let pool = &bundle.descriptor().unwrap().contracts["pool"];
        let supply = calldata(
            "supply(address,uint256,address,uint16)",
            vec![
                address(BASE_USDC),
                uint(1_500_000, 256),
                address(WALLET),
                uint(0, 16),
            ],
        );
        assert!(pool.display_call("base", &supply, None, &Host).is_some());
        assert_eq!(pool.display_ix(&[], &supply, &Host), None);
        assert_eq!(
            pool.display_account("Market", TICKET, &json!({}), &Host),
            None
        );
    }

    /// C4: an own token may not read as the native coin of any chain with
    /// one, UniFi Testnet's ETH included.
    #[test]
    fn every_native_coin_is_reserved() {
        let text = "[package]\nname = \"tokens\"\ndescription = \"Tokens.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"base\"]\n[onchain.usdc]\naddress = { base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }\ntoken = { symbol = \"USDC\", name = \"USD Coin\", decimals = 6 }\n";
        let registry =
            TokenRegistry::of(pack(&[("aomi.toml", text)]).unwrap().descriptor().unwrap()).unwrap();
        let coin = "[package]\nname = \"coin\"\ndescription = \"Coin.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"unifi-testnet\"]\n[onchain.coin]\naddress = { unifi-testnet = \"0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB\" }\ntoken = { symbol = \"ETH\", name = \"Mine\", decimals = 18 }\n";
        let bundle = pack(&[("aomi.toml", coin)]).unwrap();
        let refusal = bundle.check_tokens("acme", &registry).err();
        assert!(
            refusal.is_some_and(|r| r.message.contains("native coin ETH")),
            "unifi-testnet ETH packed as an own token"
        );
    }
}

mod review5 {
    use super::*;
    use aomi_spec::Metadata;
    use aomi_spec::display::{ToolDisplay, ToolOutcome, ToolView};

    /// C1: a token value that is empty or only spaces is no token: the
    /// whole title falls back, never "Pay 5".
    #[test]
    fn a_blank_token_renders_no_title() {
        let schema = json!({ "type": "object", "properties": {
            "chain": { "type": "string", "x-aomi": "chain" },
            "token": { "type": "string", "x-aomi": "token" },
            "amount": { "type": "string", "x-aomi": { "amount": "token" } },
        } });
        let display = ToolDisplay {
            title: Some("Pay {amount}".into()),
            ..ToolDisplay::default()
        };
        let view = ToolView::of(&schema, &display).unwrap();
        for token in ["", " ", "\t", "\u{a0}"] {
            let args = json!({ "chain": "base", "token": token, "amount": "5" });
            let shown = view.display(&args, ToolOutcome::Pending, "base", &Host);
            assert_eq!(shown.title, None, "token {token:?}");
            let unbound: Vec<Value> = (shown.chips.iter())
                .map(|c| serde_json::to_value(c).unwrap())
                .filter(|c| c["kind"] == "unbound")
                .collect();
            assert_eq!(unbound.len(), 1, "token {token:?}: {:?}", shown.chips);
            assert_eq!(unbound[0]["chain"], "base");
        }
        // A blank value a placeholder shows itself falls back too.
        let display = ToolDisplay {
            title: Some("Pay {amount} {token}".into()),
            ..ToolDisplay::default()
        };
        let view = ToolView::of(&schema, &display).unwrap();
        for token in ["", "  "] {
            let args = json!({ "chain": "base", "token": token, "amount": "5" });
            let shown = view.display(&args, ToolOutcome::Pending, "base", &Host);
            assert_eq!(shown.title, None, "token {token:?}");
        }
        let args = json!({ "chain": "base", "token": BASE_USDC, "amount": "5" });
        let shown = view.display(&args, ToolOutcome::Pending, "base", &Host);
        assert_eq!(shown.title.as_deref(), Some("Pay 5 USDC"));
    }

    fn supply() -> Vec<u8> {
        calldata(
            "supply(address,uint256,address,uint16)",
            vec![
                address(BASE_USDC),
                uint(1_500_000, 256),
                address(WALLET),
                uint(0, 16),
            ],
        )
    }

    /// R1: a write's title is its function's, wherever the write sits:
    /// reordering, dropping or editing the owned descriptor's writes never
    /// puts another write's title on a call.
    #[test]
    fn a_title_follows_its_write_not_its_position() {
        let text = format!("{HEAD}{POOL}")
            .replace(
                "write = [\"supply\", \"withdraw\"]",
                "write = [\"supply\", \"borrow\", \"withdraw\"]",
            )
            .replace(
                "supply = \"Supply {amount} {asset}\"",
                "supply = \"Supply {amount} {asset}\"\nborrow = \"Borrow {amount} {asset}\"",
            );
        let bundle = pack(&[("aomi.toml", &text)]).unwrap_or_else(|e| panic!("{}", e.message));
        let review = |descriptor: &aomi_spec::Descriptor| {
            descriptor
                .review("aave", "pool", "base", &supply(), "0", WALLET, &Host)
                .unwrap()
        };
        let mut descriptor = bundle.metadata().descriptor.unwrap();
        assert!(
            review(&descriptor).starts_with("Supply 1.5 USDC\npool.supply("),
            "{}",
            review(&descriptor)
        );
        let pool = descriptor.contracts.get_mut("pool").unwrap();
        pool.writes.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(pool.writes[0].name, "borrow");
        assert!(
            review(&descriptor).starts_with("Supply 1.5 USDC\npool.supply("),
            "{}",
            review(&descriptor)
        );
        let pool = &descriptor.contracts["pool"];
        let shown = pool.display_call("base", &supply(), None, &Host).unwrap();
        assert_eq!(shown.title.as_deref(), Some("Supply 1.5 USDC"));
        // Dropped writes leave the rest their own titles.
        let pool = descriptor.contracts.get_mut("pool").unwrap();
        pool.writes.retain(|w| w.name != "borrow");
        let shown = pool.display_call("base", &supply(), None, &Host).unwrap();
        assert_eq!(shown.title.as_deref(), Some("Supply 1.5 USDC"));
        // An edited title is the one shown.
        let at = pool.writes.iter().position(|w| w.name == "supply").unwrap();
        pool.writes[at].title = Some("Lend {amount} {asset}".into());
        let shown = pool.display_call("base", &supply(), None, &Host).unwrap();
        assert_eq!(shown.title.as_deref(), Some("Lend 1.5 USDC"));
    }

    /// R2: a stored release whose unused instruction or account type names
    /// a type it does not define (packed before pack checked them) still
    /// shows its other instructions and accounts.
    #[test]
    fn a_broken_sibling_hides_nothing_else() {
        let bundle = solana(SOLANA, false).unwrap();
        let mut row = serde_json::to_value(bundle.metadata()).unwrap();
        let staking = &mut row["descriptor"]["contracts"]["staking"];
        staking["writes"].as_array_mut().unwrap().push(json!({
            "name": "legacy", "signature": "legacy", "selector": "0x0102030405060708",
            "args": [{ "name": "x", "type": { "defined": "Missing" } }],
            "native_value": false, "checks": [], "accounts": [],
        }));
        staking["accounts"].as_array_mut().unwrap().push(json!({
            "name": "Broken",
            "type": { "kind": "struct", "fields": [{ "name": "x", "type": { "defined": "Missing" } }] },
        }));
        let metadata = Metadata::stored(&row).unwrap();
        let staking = &metadata.descriptor.as_ref().unwrap().contracts["staking"];
        let deposit = staking.writes.iter().find(|w| w.name == "deposit").unwrap();
        let mut data = hex::decode(&deposit.selector[2..]).unwrap();
        data.extend(1_000_000_000u64.to_le_bytes());
        let accounts: Vec<String> = (0..deposit.accounts.len())
            .map(|_| STATE.to_owned())
            .collect();
        let shown = staking.display_ix(&accounts, &data, &Host).unwrap();
        assert_eq!(shown.title.as_deref(), Some("Stake 1 SOL"));
        assert!(
            matches!(&shown.chips[0], Chip::Amount { address: None, amount, units: Some(units), .. }
                if amount == "1" && units == "1000000000"),
            "{:?}",
            shown.chips
        );
        let ticket = json!({ "stateAddress": STATE, "beneficiary": STATE, "lamportsAmount": 250_000_000u64, "createdEpoch": 1 });
        let shown = staking
            .display_account("TicketAccountData", TICKET, &ticket, &Host)
            .unwrap();
        assert_eq!(shown.title.as_deref(), Some("Check ticket for 0.25 SOL"));
        // The broken instruction itself has no title.
        let shown = staking.display_ix(&[], &[1, 2, 3, 4, 5, 6, 7, 8, 0], &Host);
        assert_eq!(shown.and_then(|s| s.title), None);
    }

    /// R2's class: a stored 1.0 release whose unused instruction names a
    /// type the IDL does not define (1.0 never checked) still opens and
    /// shows its other instructions; a new release is refused it, whatever
    /// the engine (RV-SDK6).
    #[test]
    fn a_1_0_release_opens_past_a_broken_instruction() {
        let idl = |defined: bool| {
            let mut idl: Value = serde_json::from_str(&read(STAKE)).unwrap();
            idl["instructions"].as_array_mut().unwrap().push(json!({
                "name": "legacy", "discriminator": [1, 2, 3, 4, 5, 6, 7, 8],
                "accounts": [], "args": [{ "name": "x", "type": { "defined": "Missing" } }],
            }));
            if defined {
                idl["types"].as_array_mut().unwrap().push(json!({
                    "name": "Missing", "type": { "kind": "struct", "fields": [{ "name": "v", "type": "u8" }] },
                }));
            }
            idl.to_string()
        };
        let text = |engine: &str| {
            format!(
                "[package]\nname = \"stake\"\ndescription = \"M.\"\nversion = \"1.0.0\"\nengine = \"{engine}\"\nchains = [\"solana\"]\n[onchain.staking]\naddress = {{ solana = \"{PROGRAM}\" }}\nwrite = [\"deposit\", \"legacy\"]\n[onchain.staking.title]\ndeposit = \"Stake SOL\"\n"
            )
        };
        let packed = |engine: &str, defined: bool| {
            pack(&[
                ("aomi.toml", text(engine).as_str()),
                ("idl/staking.json", idl(defined).as_str()),
            ])
        };
        for engine in ["^1.0", "^1.1"] {
            let refusal = packed(engine, false).err().map(|r| r.message);
            assert!(
                refusal.as_deref().is_some_and(|m| m.contains("Missing")),
                "{engine}: {refusal:?}"
            );
        }
        let bundle = packed("^1.0", true).unwrap_or_else(|e| panic!("{}", e.message));
        let reopened = swapped(&bundle, "idl/staking.json", &idl(false))
            .unwrap_or_else(|e| panic!("{}", e.message));
        let staking = &reopened.descriptor().unwrap().contracts["staking"];
        let deposit = staking.writes.iter().find(|w| w.name == "deposit").unwrap();
        let mut data = hex::decode(&deposit.selector[2..]).unwrap();
        data.extend(1_000_000_000u64.to_le_bytes());
        let accounts: Vec<String> = (0..deposit.accounts.len())
            .map(|_| STATE.to_owned())
            .collect();
        let shown = staking.display_ix(&accounts, &data, &Host).unwrap();
        assert_eq!(shown.title.as_deref(), Some("Stake SOL"));
    }
}

/// `bundle` as stored with `path` holding `text`: a release packed before
/// pack checked what it now does, reopened.
fn swapped(bundle: &Bundle, path: &str, text: &str) -> Result<Bundle, ReleaseRejection> {
    use std::io::Read;
    let mut archive = tar::Archive::new(bundle.bytes());
    let mut builder = tar::Builder::new(Vec::new());
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().to_string_lossy().into_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        if name == path {
            data = text.as_bytes().to_vec();
        }
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        builder
            .append_data(&mut header, &name, data.as_slice())
            .unwrap();
    }
    Bundle::from_tar(&builder.into_inner().unwrap(), &EvaluatorIds)
}

mod review6 {
    use super::*;

    /// The staking IDL with deposit's `lamports` typed `Lamports`, which it
    /// defines or not.
    fn lamports_idl(defined: bool) -> String {
        let mut idl: Value = serde_json::from_str(&read(STAKE)).unwrap();
        for ix in idl["instructions"].as_array_mut().unwrap() {
            if ix["name"] == "deposit" {
                ix["args"][0]["type"] = json!({ "defined": "Lamports" });
            }
        }
        if defined {
            idl["types"].as_array_mut().unwrap().push(json!({
                "name": "Lamports", "type": { "kind": "struct", "fields": [{ "name": "v", "type": "u64" }] },
            }));
        }
        idl.to_string()
    }

    /// An untitled `deposit` under `engine`.
    fn untitled(engine: &str) -> String {
        format!(
            "[package]\nname = \"stake\"\ndescription = \"M.\"\nversion = \"1.0.0\"\nengine = \"{engine}\"\nchains = [\"solana\"]\n[onchain.staking]\naddress = {{ solana = \"{PROGRAM}\" }}\nwrite = [\"deposit\"]\n"
        )
    }

    /// RV-SDK6: a new `^1.0` release whose untitled deposit names a type
    /// the IDL does not define is refused, as under `^1.1`: signing review
    /// could not read its amount.
    #[test]
    fn a_new_release_resolves_every_write() {
        for engine in ["^1.0", "^1.1"] {
            let refusal = pack(&[
                ("aomi.toml", untitled(engine).as_str()),
                ("idl/staking.json", lamports_idl(false).as_str()),
            ])
            .err()
            .map(|r| r.message);
            assert!(
                refusal.as_deref().is_some_and(|m| m.contains("Lamports")),
                "{engine}: {refusal:?}"
            );
        }
    }

    /// The same deposit in a stored 1.0 release still opens; its signing
    /// review shows the arguments' raw bytes rather than dropping the
    /// amount, and the release check refuses it as a new release.
    #[tokio::test]
    async fn a_stored_1_0_release_opens_and_shows_raw_arguments() {
        let bundle = pack(&[
            ("aomi.toml", untitled("^1.0").as_str()),
            ("idl/staking.json", lamports_idl(true).as_str()),
        ])
        .unwrap_or_else(|e| panic!("{}", e.message));
        let stored = swapped(&bundle, "idl/staking.json", &lamports_idl(false))
            .unwrap_or_else(|e| panic!("{}", e.message));
        let staking = &stored.descriptor().unwrap().contracts["staking"];
        let deposit = staking.writes.iter().find(|w| w.name == "deposit").unwrap();
        let mut data = hex::decode(&deposit.selector[2..]).unwrap();
        data.extend(1_000_000_000u64.to_le_bytes());
        let accounts: Vec<String> = (0..deposit.accounts.len())
            .map(|_| STATE.to_owned())
            .collect();
        let review = (stored.descriptor().unwrap())
            .review_ix("stake", "staking", &accounts, &data, TICKET, &Host)
            .unwrap();
        assert!(
            review.contains("arguments not decoded, raw 0x00ca9a3b00000000"),
            "{review}"
        );
        let sandbox = aomi_sandbox::Sandbox::new().unwrap();
        let refusal = (stored
            .check(&sandbox, "local", &aomi_spec::TokenRegistry::default())
            .await)
            .err();
        let refusal = refusal.map(|r| r.message);
        assert!(
            refusal.as_deref().is_some_and(|m| m.contains("Lamports")),
            "{refusal:?}"
        );
    }
}
