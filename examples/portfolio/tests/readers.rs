//! Run each reader against the same block-pinned calls, through the SDK's
//! native bindings and through its compiled component in the sandbox.
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock};

use aomi_sandbox::{self as host, HostServices, PackageConfig, PackageModule, Sandbox};
use aomi_sdk::alloy::primitives::{Address, Bytes, U256};
use aomi_sdk::alloy::provider::bindings::IMulticall3::{self, aggregate3Call};
use aomi_sdk::alloy::sol_types::SolCall;
use aomi_sdk::bindings::aomi::package::types as guest;
use aomi_sdk::bindings::exports::aomi::package::reader::Guest;
use aomi_sdk::portfolio::MULTICALL3;
use aomi_sdk::testing::{self, ChainHost};
use serde::Deserialize;
use serde_json::Value;

// Each call is recorded once, including calls shared by different batch
// sizes. A null result denotes a revert, an absent key always fails.
static CALLS: LazyLock<BTreeMap<String, Option<Bytes>>> =
    LazyLock::new(|| serde_json::from_str(include_str!("calls.json")).unwrap());

struct Replay {
    chain: u64,
    block: u64,
    reads: AtomicU32,
}

impl Replay {
    fn call(&self, to: Address, data: Bytes) -> Option<Bytes> {
        let key = format!("{}|{}|{to:#x}|{data}", self.chain, self.block);
        CALLS
            .get(&key)
            .unwrap_or_else(|| panic!("unrecorded call {key}"))
            .clone()
    }

    fn reply(&self, chain: u64, block: u64, method: &str, params: &Value) -> String {
        assert_eq!((chain, block, method), (self.chain, self.block, "eth_call"));
        self.reads.fetch_add(1, Ordering::Relaxed);
        let to = params[0]["to"].as_str().unwrap().parse().unwrap();
        let data = params[0]["data"]
            .as_str()
            .unwrap()
            .parse::<Bytes>()
            .unwrap();
        let bytes = if to == MULTICALL3 {
            let batch = aggregate3Call::abi_decode(&data).unwrap();
            let results = batch
                .calls
                .into_iter()
                .map(|call| {
                    assert!(call.allowFailure);
                    let result = self.call(call.target, call.callData);
                    IMulticall3::Result {
                        success: result.is_some(),
                        returnData: result.unwrap_or_default(),
                    }
                })
                .collect();
            aggregate3Call::abi_encode_returns(&results).into()
        } else {
            self.call(to, data).unwrap()
        };
        serde_json::to_string(&bytes).unwrap()
    }
}

impl ChainHost for Replay {
    fn evm_read(
        &self,
        chain: u64,
        view: &aomi_sdk::chain::View,
        method: &str,
        params: &str,
    ) -> Result<testing::ReadReply, testing::HostError> {
        let aomi_sdk::chain::View::Block(block) = view else {
            panic!("unpinned native read")
        };
        Ok(testing::ReadReply {
            result: self.reply(
                chain,
                *block,
                method,
                &serde_json::from_str(params).unwrap(),
            ),
            at: Some(*block),
        })
    }
}

#[async_trait::async_trait]
impl HostServices for Replay {
    async fn evm_read(
        &self,
        chain: u64,
        view: &host::View,
        method: &str,
        params: &Value,
    ) -> Result<host::ReadReply, host::Error> {
        let host::View::Block(block) = view else {
            panic!("unpinned component read")
        };
        Ok(host::ReadReply {
            result: self.reply(chain, *block, method, params),
            at: Some(*block),
        })
    }
    async fn secret(
        &self,
        _: &str,
        _: &str,
        _: host::SecretOwner,
        _: Option<&str>,
    ) -> Option<String> {
        panic!("unexpected secret read")
    }
    async fn svm_read(&self, _: &str, _: &str, _: &Value) -> Result<host::ReadReply, host::Error> {
        panic!("unexpected Solana read")
    }
    async fn simulate(&self, _: &host::SimRequest) -> Result<host::SimResult, host::Error> {
        panic!("unexpected simulation")
    }
}

#[derive(Deserialize)]
struct Case {
    id: String,
    chain: u64,
    block: u64,
    reads: u32,
    #[serde(flatten)]
    op: Operation,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Operation {
    Confirm {
        confirm: String,
        expected: bool,
    },
    Read {
        wallet: String,
        positions: Vec<Position>,
        #[serde(default)]
        sizes: Vec<usize>,
    },
}

#[derive(Debug, Deserialize, PartialEq, Clone)]
struct Position {
    contract: String,
    legs: Vec<(String, String, String)>,
}

// The LP examples also pin the holder's proportional share of each reserve.
impl Position {
    fn derive_shares(&mut self) {
        let [held, supply, reserves @ ..] = &self.legs[..] else {
            panic!("missing LP legs")
        };
        assert_eq!(held.0, "held");
        assert_eq!(supply.0, "total-supply");
        let held: U256 = held.2.parse().unwrap();
        let supply: U256 = supply.2.parse().unwrap();
        let derived = reserves
            .iter()
            .map(|(role, asset, raw)| {
                assert_eq!(role, "reserve");
                let amount = raw.parse::<U256>().unwrap() * held / supply;
                ("derived".into(), asset.clone(), amount.to_string())
            })
            .collect::<Vec<_>>();
        self.legs.extend(derived);
    }
}

// wit-bindgen and wasmtime generate distinct Rust types for the same WIT.
macro_rules! positions {
    ($types:ident, $rows:expr) => {{
        use $types::{LegRole, PositionKind};
        $rows
            .into_iter()
            .map(|row| {
                assert!(row.id.is_none() && row.health.is_none() && row.range.is_none());
                let mut position = Position {
                    contract: row.contract,
                    legs: row
                        .legs
                        .into_iter()
                        .map(|leg| {
                            let role = match leg.role {
                                LegRole::Held => "held",
                                LegRole::TotalSupply => "total-supply",
                                LegRole::Reserve => "reserve",
                                LegRole::Supplied => "supplied",
                                LegRole::Borrowed => "borrowed",
                                LegRole::Underlying => "underlying",
                                other => panic!("unexpected leg {other:?}"),
                            };
                            (role.into(), leg.asset, leg.amount)
                        })
                        .collect(),
                };
                match row.kind {
                    PositionKind::PoolShare => position.derive_shares(),
                    PositionKind::Vault => assert_eq!(position.legs[0].0, "held"),
                    PositionKind::Lending => assert!(matches!(
                        position.legs[0].0.as_str(),
                        "supplied" | "borrowed"
                    )),
                    other => panic!("unexpected position {other:?}"),
                }
                position
            })
            .collect::<Vec<_>>()
    }};
}

fn cases(json: &str) -> Vec<Case> {
    let mut cases = Vec::new();
    for case in serde_json::from_str::<Vec<Case>>(json).unwrap() {
        if let Operation::Read {
            wallet,
            positions,
            sizes,
        } = &case.op
            && !sizes.is_empty()
        {
            for size in sizes {
                cases.push(Case {
                    id: format!("{}-{size}", case.id),
                    op: Operation::Read {
                        wallet: wallet.clone(),
                        positions: positions.iter().cycle().take(*size).cloned().collect(),
                        sizes: Vec::new(),
                    },
                    ..case
                });
            }
        } else {
            cases.push(case);
        }
    }
    cases
}

fn native<T: Guest>(reader: &str, json: &str) {
    for Case {
        id,
        chain,
        block,
        reads,
        op,
    } in cases(json)
    {
        let replay = Rc::new(Replay {
            chain,
            block,
            reads: AtomicU32::new(0),
        });
        let ctx = guest::ReadContext {
            chain: guest::Chain::Evm(chain),
            block: Some(block),
        };
        testing::with_chain_host(replay.clone(), || match op {
            Operation::Confirm { confirm, expected } => assert_eq!(
                T::confirm(reader.into(), confirm, ctx).unwrap(),
                expected,
                "{id}"
            ),
            Operation::Read {
                wallet, positions, ..
            } => {
                let items = positions
                    .iter()
                    .map(|p| guest::Item::Contract(p.contract.clone()))
                    .collect();
                let rows = T::read(reader.into(), items, wallet, ctx).unwrap();
                assert_eq!(positions!(guest, rows), positions, "{id}");
            }
        });
        assert_eq!(replay.reads.load(Ordering::Relaxed), reads, "{id}");
    }
}

/// `dir` is the package folder, relative to `packages/`.
async fn component(sandbox: &Sandbox, dir: &str, reader: &str, json: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let name = dir.rsplit('/').next().unwrap();
    let file = name.replace('-', "_");
    let wasm = std::fs::read(path.join(format!("../../target/wasm32-wasip2/release/{file}.wasm")))
        .unwrap();
    let config = PackageConfig::from_aomi_yaml(
        &std::fs::read_to_string(path.join(format!("packages/{dir}/aomi.yaml"))).unwrap(),
    )
    .unwrap();
    let module = PackageModule::new(sandbox, &wasm, config, name.into())
        .await
        .unwrap();
    for Case {
        id,
        chain,
        block,
        reads,
        op,
    } in cases(json)
    {
        let replay = Arc::new(Replay {
            chain,
            block,
            reads: AtomicU32::new(0),
        });
        let ctx = host::ReadContext {
            chain: host::Chain::Evm(chain),
            block: Some(block),
        };
        let count = match op {
            Operation::Confirm { confirm, expected } => {
                let out = sandbox
                    .confirm(&module, reader, &confirm, ctx, replay)
                    .await;
                assert_eq!(out.result.unwrap(), expected, "{id}");
                out.chain_reads
            }
            Operation::Read {
                wallet, positions, ..
            } => {
                let items = positions
                    .iter()
                    .map(|p| host::Item::Contract(p.contract.clone()))
                    .collect::<Vec<_>>();
                let out = sandbox
                    .read(&module, reader, &items, &wallet, ctx, replay)
                    .await;
                assert_eq!(positions!(host, out.result.unwrap()), positions, "{id}");
                out.chain_reads
            }
        };
        assert_eq!(count, reads, "{id}");
    }
}

#[test]
fn native_readers() {
    native::<erc4626::AomiPackage>("vaults", include_str!("erc4626.json"));
    native::<uniswap_v2::AomiPackage>("v2_pairs", include_str!("uniswap-v2.json"));
    native::<aave_v3::AomiPackage>("v3_accounts", include_str!("aave-v3.json"));
    native::<evm_lend::AomiPackage>("account", include_str!("evm-lend.json"));
}

#[tokio::test]
#[ignore = "scripts/examples.sh builds the components before running this test"]
async fn component_readers() {
    let sandbox = Sandbox::new().unwrap();
    component(&sandbox, "erc4626", "vaults", include_str!("erc4626.json")).await;
    component(
        &sandbox,
        "uniswap-v2",
        "v2_pairs",
        include_str!("uniswap-v2.json"),
    )
    .await;
    component(
        &sandbox,
        "aave-v3",
        "v3_accounts",
        include_str!("aave-v3.json"),
    )
    .await;
    component(
        &sandbox,
        "../../evm-lend/packages/evm-lend",
        "account",
        include_str!("evm-lend.json"),
    )
    .await;
}
