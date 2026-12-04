//! `[onchain]` names, icons, interfaces and tokens (CONTRACT.md §17), each
//! rule packed from a folder as `aomi build` packs it, and the signing
//! review of a decoded call.

use alloy_dyn_abi::DynSolValue;
use alloy_json_abi::Function;
use alloy_primitives::{Address, U256};
use aomi_spec::{
    BuiltBy, Bundle, Decimals, EvaluatorIds, Metadata, OwnToken, RejectionCode, ReleaseRejection,
    TokenEntry, TokenRegistry,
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
const PROGRAM: &str = "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD";
const KEY: &str = "11111111111111111111111111111111";

const HEAD: &str = r#"[package]
name = "aave"
description = "Aave v3."
version = "1.0.0"
engine = "^1.1"
chains = ["ethereum", "base"]
"#;

const POOL: &str = r#"
[onchain.pool]
name = "Aave pool"
icon = "icons/pool.svg"
address = { ethereum = "0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2", base = "0xA238Dd80C259a72e81d7e4664a9801593F98d1c5" }
write = ["supply", "withdraw"]

[onchain.usdc]
address = { ethereum = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48", base = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913" }
token = "aomi/tokens"

[onchain.ausdc]
address = { base = "0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB" }
interface = "abi/atoken.json"
write = ["approve"]
token = { symbol = "aUSDC", name = "Aave USDC", decimals = 6, icon = "icons/atoken.svg", underlying = "usdc", tags = ["usd-stable"] }

[onchain.aweth]
address = { base = "0xD4a0e0b9149BCee3C920d2E00b5dE09138fd8bb7" }
interface = "abi/atoken.json"
write = ["approve"]
token = { symbol = "aWETH", name = "Aave WETH", decimals = 18, icon = "icons/atoken.svg" }
"#;

/// The registry: aomi/tokens' USDC on Base.
const TOKENS: &str = "[package]\nname = \"tokens\"\ndescription = \"Tokens.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"base\"]\n[onchain.usdc]\naddress = { base = \"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913\" }\ntoken = { symbol = \"USDC\", name = \"USD Coin\", decimals = 6, tags = [\"usd-stable\"] }\n";

/// A folder with `files`, the Aave ABIs and two icons.
fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let base: Vec<(&str, String)> = vec![
        ("abi/pool.json", read(&format!("{AAVE}/abi/pool.json"))),
        ("abi/atoken.json", read(&format!("{AAVE}/abi/usdc.json"))),
        ("icons/pool.svg", ICON.into()),
        ("icons/atoken.svg", ICON.into()),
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

/// The refusal of the Aave package with `onchain` as its `[onchain]`.
fn refused(onchain: &str) -> String {
    let refusal = pack(&[("aomi.toml", &format!("{HEAD}{onchain}"))])
        .err()
        .unwrap();
    refusal.message
}

fn registry() -> TokenRegistry {
    let bundle = pack(&[("aomi.toml", TOKENS)]).unwrap();
    TokenRegistry::of(bundle.descriptor().unwrap()).unwrap()
}

/// A package whose one entry, at `at` on Base, declares `token`.
fn own(at: &str, token: &str) -> Bundle {
    let text = format!("{HEAD}[onchain.coin]\naddress = {{ base = \"{at}\" }}\n{token}\n");
    pack(&[("aomi.toml", &text)]).unwrap_or_else(|e| panic!("{}", e.message))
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

/// `bundle` as stored with `path` holding `bytes`: a release packed before
/// pack wrote or checked what it now does, reopened.
fn swapped(bundle: &Bundle, path: &str, bytes: &[u8]) -> Result<Bundle, ReleaseRejection> {
    use std::io::Read;
    let mut archive = tar::Archive::new(bundle.bytes());
    let mut builder = tar::Builder::new(Vec::new());
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().to_string_lossy().into_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        if name == path {
            data = bytes.to_vec();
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

#[test]
fn names_tokens_and_interfaces_compile_into_the_descriptor() {
    let bundle = aave("").unwrap();
    let descriptor = bundle.descriptor().unwrap();
    let pool = &descriptor.contracts["pool"];
    assert_eq!(pool.name.as_deref(), Some("Aave pool"));
    assert_eq!(pool.icon.as_deref(), Some("icons/pool.svg"));
    assert_eq!(pool.interface.as_deref(), Some("abi/pool.json"));
    let usdc = &descriptor.contracts["usdc"];
    assert_eq!(usdc.token, Some(TokenEntry::Registry("aomi/tokens".into())));
    // Two entries share one interface file, packed once.
    for label in ["ausdc", "aweth"] {
        let d = &descriptor.contracts[label];
        assert_eq!(d.interface.as_deref(), Some("abi/atoken.json"));
        assert_eq!(d.writes[0].signature, "approve(address,uint256)");
    }
    assert!(bundle.member("abi/ausdc.json").is_none());
    // Own token decimals are per chain in the descriptor.
    let Some(TokenEntry::Own(OwnToken {
        decimals,
        underlying,
        tags,
        ..
    })) = &descriptor.contracts["ausdc"].token
    else {
        panic!("ausdc is an own token");
    };
    assert_eq!(decimals, &Decimals::PerChain([("base".into(), 6)].into()));
    assert_eq!(underlying.as_deref(), Some("usdc"));
    assert_eq!(tags, &["usd-stable"]);
    let file: Value = serde_json::from_slice(bundle.member("descriptor.json").unwrap()).unwrap();
    assert_eq!(file["contracts"]["pool"]["name"], "Aave pool");
    assert_eq!(
        file["contracts"]["ausdc"]["token"]["tags"],
        json!(["usd-stable"])
    );
    assert!(bundle.member("icons/atoken.svg").is_some());
    Bundle::open(bundle.bytes().to_vec(), &EvaluatorIds).unwrap();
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
    assert!(with("name = \"Pool\u{202e}\"").contains("invisible characters"));
    assert!(with("name = \" Pool\"").contains("surrounding spaces"));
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
    for tags in ["[\"stable\"]", "[\"wrapped\", \"wrapped\"]"] {
        let refusal = token(&format!(
            "{{ symbol = \"X\", name = \"X\", decimals = 6, tags = {tags} }}"
        ));
        assert!(
            refusal.contains("usd-stable, policy, wrapped, bridged"),
            "{refusal}"
        );
    }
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
fn an_interface_is_a_json_file_in_the_package() {
    let entry = |interface: &str| {
        refused(&format!(
            "[onchain.pool]\naddress = {{ base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }}\nwrite = [\"supply\"]\ninterface = {interface}\n"
        ))
    };
    for path in [
        "\"../pool.json\"",
        "\"/abi/pool.json\"",
        "\"abi/pool.txt\"",
        "\"descriptor.json\"",
        "\"provenance.json\"",
    ] {
        let refusal = entry(path);
        assert!(
            refusal.contains("is a .json file in the package"),
            "{path}: {refusal}"
        );
    }
    let refusal = entry("\"abi/none.json\"");
    assert!(refusal.contains("abi/none.json"), "{refusal}");
    // A shared file one address-only entry names is still a member.
    let text = format!(
        "{HEAD}[onchain.pool]\naddress = {{ base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }}\nwrite = [\"supply\"]\n[onchain.other]\naddress = {{ base = \"0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB\" }}\ninterface = \"abi/pool.json\"\n"
    );
    let bundle = pack(&[("aomi.toml", &text)]).unwrap();
    assert!(bundle.member("abi/pool.json").is_some());
}

#[test]
fn keys_1_1_need_engine_1_1() {
    let to_1_0 = |text: &str| text.replace("engine = \"^1.1\"", "engine = \"^1.0\"");
    let refusal = pack(&[("aomi.toml", &to_1_0(&format!("{HEAD}{POOL}")))])
        .err()
        .unwrap();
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
    let plain = "[onchain.pool]\naddress = { base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\nwrite = [\"supply\"]\n";
    for key in ["name = \"Pool\"\n", "interface = \"abi/pool.json\"\n"] {
        for engine in ["^1.0", "^1.0.1"] {
            let text = format!("{HEAD}{plain}{key}")
                .replace("engine = \"^1.1\"", &format!("engine = \"{engine}\""));
            let refusal = pack(&[("aomi.toml", &text)]).err().unwrap();
            assert_eq!(refusal.code, RejectionCode::EngineInvalid, "{key}");
        }
    }
}

/// The model words every title: 1.1 has no title, amount or display key.
#[test]
fn titles_and_display_keys_are_refused() {
    let plain = "[onchain.pool]\naddress = { base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\nwrite = [\"supply\"]\n";
    let refusal = refused(&format!(
        "{plain}[onchain.pool.title]\nsupply = \"Supply {{asset}}\"\n"
    ));
    assert!(refusal.contains("the model words titles"), "{refusal}");
    for key in [
        "[onchain.pool.amounts]\namount = \"asset\"\n",
        "tokens = [\"pool\"]\n",
        "account = true\n",
    ] {
        let refusal = refused(&format!("{plain}{key}"));
        assert!(refusal.contains("unknown field"), "{key}: {refusal}");
    }
    let text = format!("{HEAD}{plain}[tools.swap]\ntitle = \"Swap\"\n");
    let refusal = pack(&[("aomi.toml", &text)]).err().unwrap().message;
    assert!(refusal.contains("unknown field `title`"), "{refusal}");
}

/// What 1.0 packed for `examples/evm-lend` (titles and all), which its
/// compiled component hashes.
const EVM_LEND_1_0: &str = r#"{"contracts":{"pool":{"address":{"base":"0xa238dd80c259a72e81d7e4664a9801593f98d1c5"},"approval_spender":true,"family":"evm","interface":"abi/pool.json","reads":["getUserAccountData"],"verify":null,"writes":[{"checks":[{"at":{"arg":2},"expect":"$wallet","name":"onBehalfOf"}],"name":"supply","native_value":false,"selector":"0x617ba037","signature":"supply(address,uint256,address,uint16)","title":"Supply {asset}"},{"checks":[{"at":{"arg":2},"expect":"$wallet","name":"to"}],"name":"withdraw","native_value":false,"selector":"0x69328dec","signature":"withdraw(address,uint256,address)","title":"Withdraw {asset}"}]}}}"#;

/// A 1.0 package with write titles repacks to the `descriptor.json` 1.0
/// wrote, so its component still matches, and its release row loads.
#[test]
fn a_1_0_package_repacks_to_its_1_0_descriptor() {
    let pool = read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../examples/evm-lend/packages/evm-lend/abi/pool.json"
    ));
    let text = r#"[package]
name = "evm-lend"
description = "Lend."
version = "1.0.0"
engine = "^1.0"
chains = ["base"]
[onchain.pool]
address = { base = "0xA238Dd80C259a72e81d7e4664a9801593F98d1c5" }
write = ["supply", "withdraw"]
approval_spender = true
[onchain.pool.check]
supply = { onBehalfOf = "$wallet" }
withdraw = { to = "$wallet" }
[onchain.pool.title]
supply = "Supply {asset}"
withdraw = "Withdraw {asset}"
"#;
    let bundle = pack(&[("aomi.toml", text), ("abi/pool.json", &pool)]).unwrap();
    assert_eq!(
        bundle.member("descriptor.json").unwrap(),
        EVM_LEND_1_0.as_bytes()
    );
    let row = Metadata::stored(&json!(bundle.metadata())).unwrap();
    assert_eq!(row.descriptor.as_ref(), bundle.descriptor());
}

/// A `descriptor.json` of the wrong shape is refused, not a panic.
#[test]
fn a_misshapen_descriptor_is_refused() {
    let bundle = aave("").unwrap();
    for file in ["[]", r#"{"contracts":{"pool":[]}}"#] {
        let refusal = swapped(&bundle, "descriptor.json", file.as_bytes())
            .err()
            .unwrap();
        assert!(
            refusal.message.contains("pack it again"),
            "{file}: {}",
            refusal.message
        );
    }
}

/// A member under a symlinked directory that leads out of the package is
/// refused, not copied.
#[cfg(unix)]
#[test]
fn an_interface_may_not_leave_the_package() {
    let outside = folder(&[]);
    let dir = folder(&[(
        "aomi.toml",
        &format!(
            "{HEAD}[onchain.pool]\naddress = {{ base = \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }}\ninterface = \"shared/pool.json\"\nwrite = [\"supply\"]\n"
        ),
    )]);
    std::os::unix::fs::symlink(outside.path().join("abi"), dir.path().join("shared")).unwrap();
    let refusal = Bundle::pack(dir.path(), None, &EvaluatorIds, &BuiltBy::spec())
        .err()
        .unwrap();
    assert!(
        refusal.message.contains("outside the package"),
        "{}",
        refusal.message
    );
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
    let gateway_abi = read(&format!("{AAVE}/abi/gateway.json"));
    let bundle = pack(&[
        ("aomi.toml", &text),
        ("onchain.toml", gateway),
        ("abi/gateway.json", &gateway_abi),
    ])
    .unwrap();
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
}

#[test]
fn a_registry_address_takes_its_decimals_too() {
    let registry = registry();
    // Same symbol and name, other decimals: a conflict, not the token.
    let bundle = own(
        BASE_USDC,
        "token = { symbol = \"USDC\", name = \"USD Coin\", decimals = 18 }",
    );
    let refusal = bundle.check_tokens("acme", &registry).unwrap_err().message;
    assert!(refusal.contains("6 decimals"), "{refusal}");
    // Tags are the registry's to give: the facts are symbol, name, decimals.
    own(
        BASE_USDC,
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
    // Every chain with a native coin reserves it, UniFi Testnet's ETH too.
    let coin = "[package]\nname = \"coin\"\ndescription = \"Coin.\"\nversion = \"1.0.0\"\nengine = \"^1.1\"\nchains = [\"unifi-testnet\"]\n[onchain.coin]\naddress = { unifi-testnet = \"0x4e65fE4DbA92790696d040ac24Aa414708F5c0AB\" }\ntoken = { symbol = \"ETH\", name = \"Mine\", decimals = 18 }\n";
    let refusal = (pack(&[("aomi.toml", coin)]).unwrap())
        .check_tokens("acme", &registry)
        .err();
    assert!(refusal.is_some_and(|r| r.message.contains("native coin ETH")));
}

#[test]
fn a_registry_gives_one_address_one_set_of_facts() {
    let bundle = pack(&[("aomi.toml", TOKENS)]).unwrap();
    let mut descriptor = bundle.descriptor().unwrap().clone();
    let mut twin = descriptor.contracts["usdc"].clone();
    twin.token = Some(TokenEntry::Own(OwnToken {
        symbol: "USDC".into(),
        name: "USD Coin".into(),
        decimals: Decimals::All(18),
        icon: None,
        underlying: None,
        tags: Vec::new(),
    }));
    descriptor.contracts.insert("usdc18".into(), twin);
    let error = TokenRegistry::of(&descriptor).unwrap_err();
    assert!(error.contains("is also USDC"), "{error}");
}

#[test]
fn only_the_registry_itself_is_exempt() {
    // A registry release whose USDC now has 18 decimals: held against the
    // live registry, it conflicts; as aomi/tokens it is exempt.
    let text = TOKENS.replace("decimals = 6", "decimals = 18");
    let bundle = pack(&[("aomi.toml", &text)]).unwrap();
    assert!(bundle.check_tokens("local", &registry()).is_err());
    bundle.check_tokens("aomi", &registry()).unwrap();
}

/// The signing review is the decoded call: labels, `wallet`, base units.
#[test]
fn a_review_reads_the_decoded_call() {
    let bundle = aave("").unwrap();
    let descriptor = bundle.descriptor().unwrap();
    let supply = calldata(
        "supply(address,uint256,address,uint16)",
        vec![
            address(BASE_USDC),
            uint(1_500_000, 256),
            address(WALLET),
            uint(0, 16),
        ],
    );
    let review = descriptor.review("pool", "base", &supply, "0", WALLET);
    assert_eq!(
        review.as_deref(),
        Some(
            "pool.supply(asset: usdc, amount: 1500000, onBehalfOf: wallet, referralCode: 0); integers in base units"
        )
    );
    // Not one of its writes, or calldata that does not decode: no review.
    assert_eq!(
        descriptor.review("pool", "base", &supply[..40], "0", WALLET),
        None
    );
    let borrow = calldata(
        "borrow(address,uint256,uint256,uint16,address)",
        vec![
            address(BASE_USDC),
            uint(1, 256),
            uint(2, 256),
            uint(0, 16),
            address(WALLET),
        ],
    );
    assert_eq!(
        descriptor.review("pool", "base", &borrow, "0", WALLET),
        None
    );
}

/// The staking IDL with an extra instruction `legacy` whose argument names a
/// type it defines or not.
fn legacy_idl(defined: bool) -> String {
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
}

fn staking(engine: &str, write: &str, idl: &str) -> Result<Bundle, ReleaseRejection> {
    let text = format!(
        "[package]\nname = \"stake\"\ndescription = \"M.\"\nversion = \"1.0.0\"\nengine = \"{engine}\"\nchains = [\"solana\"]\n[onchain.staking]\naddress = {{ solana = \"{PROGRAM}\" }}\nwrite = {write}\n"
    );
    pack(&[("aomi.toml", &text), ("idl/staking.json", idl)])
}

/// A new release resolves every Solana write's argument types, whatever
/// the engine; a stored 1.0 release (1.0 never checked) still opens, its
/// review shows what did not decode as raw bytes, and the release check
/// refuses it as new.
#[tokio::test]
async fn solana_writes_resolve_in_a_new_release_only() {
    let writes = "[\"deposit\", \"legacy\"]";
    for engine in ["^1.0", "^1.1"] {
        let refusal = staking(engine, writes, &legacy_idl(false)).err();
        assert!(
            refusal.is_some_and(|r| r.message.contains("Missing")),
            "{engine}"
        );
    }
    let bundle = staking("^1.0", writes, &legacy_idl(true)).unwrap();
    let stored = swapped(&bundle, "idl/staking.json", legacy_idl(false).as_bytes())
        .unwrap_or_else(|e| panic!("{}", e.message));
    let descriptor = stored.descriptor().unwrap();
    let writes = &descriptor.contracts["staking"].writes;
    let deposit = writes.iter().find(|w| w.name == "deposit").unwrap();
    let mut data = hex::decode(&deposit.selector[2..]).unwrap();
    data.extend(1_000_000_000u64.to_le_bytes());
    let accounts = vec![KEY.to_owned(); 12];
    let review = descriptor
        .review_ix("staking", &accounts, &data, KEY)
        .unwrap();
    assert!(
        review.starts_with("staking.deposit(lamports: 1000000000"),
        "{review}"
    );
    assert!(review.ends_with("; integers in base units"), "{review}");
    let legacy = writes.iter().find(|w| w.name == "legacy").unwrap();
    let mut data = hex::decode(&legacy.selector[2..]).unwrap();
    data.push(7);
    let review = descriptor
        .review_ix("staking", &accounts, &data, KEY)
        .unwrap();
    assert!(
        review.ends_with("arguments not decoded, raw 0x07"),
        "{review}"
    );
    let sandbox = aomi_sandbox::Sandbox::new().unwrap();
    let refusal = stored
        .check(&sandbox, "local", &TokenRegistry::default())
        .await
        .err();
    assert!(refusal.is_some_and(|r| r.message.contains("Missing")));
}
