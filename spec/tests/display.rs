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
    fn contract(&self, _: &str, _: &str) -> Option<String> {
        None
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
                decimals: Some(6),
                token: Some(usdc()),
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

#[test]
fn a_read_renders_its_inputs_and_outputs() {
    let bundle = aave("").unwrap();
    let pool = &bundle.descriptor().unwrap().contracts["pool"];
    let data = calldata("getUserAccountData(address)", vec![address(WALLET)]);
    let output = DynSolValue::Tuple((0..6).map(|i| uint(i, 256)).collect()).abi_encode_params();
    let shown = pool
        .display_call("base", &data, Some(&output), &Host)
        .unwrap();
    assert_eq!(shown.title.as_deref(), Some("Check position of Rabby"));
}

#[test]
fn display_keys_need_engine_1_1() {
    let text = format!("{HEAD}{POOL}").replace("engine = \"^1.1\"", "engine = \"^1.0\"");
    let refusal = pack(&[("aomi.toml", &text)]).err().unwrap();
    assert_eq!(refusal.code, RejectionCode::EngineInvalid);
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
    assert!(token("{ symbol = \"US DC\", name = \"x\", decimals = 6 }").contains("no spaces"));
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
    // A read's output binds to a read's address input.
    let text = format!(
        "{HEAD}[onchain.pool]\naddress = {{ base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }}\n[onchain.pool.amounts]\n\"result.totalDebtBase\" = \"user\"\n[onchain.pool.title]\ngetUserAccountData = \"Owe {{result.totalDebtBase}} {{user}}\"\n"
    );
    pack(&[("aomi.toml", &text)]).unwrap();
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
        .display_account("TicketAccountData", &ticket, &Host)
        .unwrap();
    assert_eq!(shown.title.as_deref(), Some("Check ticket for 0.25 SOL"));
    assert!(staking.display_account("Nothing", &ticket, &Host).is_none());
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
    use aomi_spec::display::{Chip, ToolDisplay, check_tool, tool_display};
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
        };
        check_tool(&schema, &display).unwrap();
        let args = json!({ "chain_id": 8453, "token_in": super::BASE_USDC, "token_out": super::BASE_USDC, "amount_in": "2" });
        let out = json!({ "amount_out": "1990000" });
        let shown = tool_display(
            &schema,
            Some(title),
            &args,
            Some(&out),
            "8453",
            &super::Host,
        );
        assert_eq!(shown.title.as_deref(), Some("Swap 2 USDC for USDC"));
        assert!(matches!(&shown.chips[0], Chip::Amount { amount, .. } if amount == "2"));
        let got = "Got {result.amount_out} {token_out}";
        let shown = tool_display(&schema, Some(got), &args, Some(&out), "8453", &super::Host);
        assert_eq!(shown.title.as_deref(), Some("Got 1.99 USDC"));
        // Without its result the title does not render; the chips do.
        let shown = tool_display(&schema, Some(got), &args, None, "8453", &super::Host);
        assert_eq!((shown.title, shown.chips.len()), (None, 1));

        // The provider never sees x-aomi.
        let provider = aomi_spec::tool_schema::normalize_tool_schema(schema.clone());
        assert!(!provider.to_string().contains("x-aomi"));
        let refused = check_tool(
            &schema,
            &ToolDisplay {
                title: Some("Swap {slippage_bps}".into()),
                ..display
            },
        );
        assert!(refused.unwrap_err().contains("bound to no token"));
    }
}
