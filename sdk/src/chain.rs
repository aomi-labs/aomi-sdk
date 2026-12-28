//! Read-only chain access over the host's `evm-read` and `svm-read`: plain
//! JSON-RPC params in, the JSON `result` out. With the `alloy` feature,
//! [`Evm::provider`] is an alloy provider over the same import.

use serde_json::{Value, json};

use crate::Result;
use crate::bindings::aomi::package::chain as host;

#[cfg(not(target_arch = "wasm32"))]
use crate::testing::host::{evm_read, svm_read};
#[cfg(target_arch = "wasm32")]
use host::{evm_read, svm_read};

pub use host::View;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod fake;
#[cfg(feature = "evm")]
mod provider;

/// The host's EVM chains by name and id (`[package] chains` words).
pub const EVM_CHAINS: &[(&str, u64)] = &[
    ("ethereum", 1),
    ("sepolia", 11155111),
    ("arbitrum", 42161),
    ("arbitrum-sepolia", 421614),
    ("optimism", 10),
    ("polygon", 137),
    ("base", 8453),
    ("base-sepolia", 84532),
    ("megaeth", 4326),
    ("robinhood", 4663),
    ("robinhood-testnet", 46630),
    ("monad", 143),
    ("monad-testnet", 10143),
    ("arc", 5042),
    ("arc-testnet", 5042002),
    ("unifi-testnet", 2092151908),
    ("bsc", 56),
    ("gnosis", 100),
    ("unichain", 130),
    ("zksync-era", 324),
    ("worldchain", 480),
    ("stable", 988),
    ("hyperevm", 999),
    ("plasma", 9745),
    ("tempo", 4217),
    ("avalanche", 43114),
    ("katana", 747474),
];

/// The chain name of an EVM chain id, as generated `ADDRESS` tables key it.
pub fn evm_chain_name(id: u64) -> Option<&'static str> {
    EVM_CHAINS.iter().find(|(_, i)| *i == id).map(|(n, _)| *n)
}

/// Reads on an EVM chain, at the latest block unless [`Evm::at`] says otherwise.
pub fn evm(chain_id: u64) -> Evm {
    Evm {
        chain_id,
        view: View::Latest,
    }
}

/// Reads on a Solana cluster ("mainnet", "devnet"; the host also accepts
/// "mainnet-beta"), at latest state.
pub fn svm(cluster: impl Into<String>) -> Svm {
    Svm {
        cluster: cluster.into(),
    }
}

#[derive(Clone, Debug)]
pub struct Evm {
    chain_id: u64,
    view: View,
}

impl Evm {
    /// Which state the reads see: latest, an exact block, or after this
    /// thread's staged transactions.
    pub fn at(mut self, view: View) -> Self {
        self.view = view;
        self
    }

    /// One allowlisted JSON-RPC method. The view decides the block, so a block
    /// parameter must be "latest" or absent.
    pub async fn read(&self, method: &str, params: Value) -> Result<Value> {
        let reply = evm_read(self.chain_id, &self.view, method, &params.to_string())?;
        Ok(serde_json::from_str(&reply.result)?)
    }

    /// `eth_call` with a transaction object (`to`, `data`, …).
    pub async fn call(&self, tx: Value) -> Result<Value> {
        self.read("eth_call", json!([tx, "latest"])).await
    }

    pub async fn balance(&self, address: &str) -> Result<Value> {
        self.read("eth_getBalance", json!([address, "latest"]))
            .await
    }

    pub async fn code(&self, address: &str) -> Result<Value> {
        self.read("eth_getCode", json!([address, "latest"])).await
    }

    pub async fn nonce(&self, address: &str) -> Result<Value> {
        self.read("eth_getTransactionCount", json!([address, "latest"]))
            .await
    }

    pub async fn block_number(&self) -> Result<Value> {
        self.read("eth_blockNumber", json!([])).await
    }

    pub async fn receipt(&self, hash: &str) -> Result<Value> {
        self.read("eth_getTransactionReceipt", json!([hash])).await
    }

    pub async fn transaction(&self, hash: &str) -> Result<Value> {
        self.read("eth_getTransactionByHash", json!([hash])).await
    }
}

#[derive(Clone, Debug)]
pub struct Svm {
    cluster: String,
}

impl Svm {
    /// One allowlisted Solana JSON-RPC method.
    pub async fn read(&self, method: &str, params: Value) -> Result<Value> {
        let reply = svm_read(&self.cluster, method, &params.to_string())?;
        Ok(serde_json::from_str(&reply.result)?)
    }

    /// `getAccountInfo`, data base64-encoded.
    pub async fn account(&self, address: &str) -> Result<Value> {
        self.read("getAccountInfo", json!([address, { "encoding": "base64" }]))
            .await
    }

    pub async fn balance(&self, address: &str) -> Result<Value> {
        self.read("getBalance", json!([address])).await
    }

    /// `getTokenAccountsByOwner`; `filter` is `{"mint": ..}` or `{"programId": ..}`.
    pub async fn token_accounts(&self, owner: &str, filter: Value) -> Result<Value> {
        self.read(
            "getTokenAccountsByOwner",
            json!([owner, filter, { "encoding": "jsonParsed" }]),
        )
        .await
    }

    /// `getSignaturesForAddress`, newest first.
    pub async fn signatures(&self, address: &str, limit: u32) -> Result<Value> {
        self.read(
            "getSignaturesForAddress",
            json!([address, { "limit": limit }]),
        )
        .await
    }

    pub async fn transaction(&self, signature: &str) -> Result<Value> {
        self.read(
            "getTransaction",
            json!([signature, { "encoding": "json", "maxSupportedTransactionVersion": 1 }]),
        )
        .await
    }

    /// `getTransaction` with `encoding: "base64"` and `maxSupportedTransactionVersion: 1`.
    pub async fn transaction_base64(&self, signature: &str) -> Result<Value> {
        self.read(
            "getTransaction",
            json!([signature, { "encoding": "base64", "maxSupportedTransactionVersion": 1 }]),
        )
        .await
    }

    /// `getMultipleAccounts`, data base64-encoded.
    pub async fn multiple_accounts(&self, addresses: &[&str]) -> Result<Value> {
        self.read(
            "getMultipleAccounts",
            json!([addresses, { "encoding": "base64" }]),
        )
        .await
    }

    /// `getTokenLargestAccounts` for a mint address.
    pub async fn token_largest_accounts(&self, mint: &str) -> Result<Value> {
        self.read("getTokenLargestAccounts", json!([mint])).await
    }

    /// `getTokenSupply` for a mint address.
    pub async fn token_supply(&self, mint: &str) -> Result<Value> {
        self.read("getTokenSupply", json!([mint])).await
    }

    /// `getSlot` at latest state.
    pub async fn slot(&self) -> Result<u64> {
        let slot = self.read("getSlot", json!([])).await?;
        slot.as_u64()
            .ok_or_else(|| crate::err("svm_read_invalid", format!("slot {slot}")))
    }

    /// `getBlock` with caller-supplied config (`encoding`,
    /// `transactionDetails`, `rewards`, `commitment`);
    /// `maxSupportedTransactionVersion` is set to 1. A reply over 1 MiB is
    /// refused, and a full mainnet block is several, so ask for
    /// `"transactionDetails": "signatures"` and `"rewards": false` and read
    /// the transactions you need one by one.
    pub async fn block(&self, slot: u64, mut config: Value) -> Result<Value> {
        config["maxSupportedTransactionVersion"] = json!(1);
        self.read("getBlock", json!([slot, config])).await
    }

    /// `getProgramAccounts` with caller-supplied config (`encoding`, `filters`,
    /// `dataSlice`). The host wants one to four filters, at least one of
    /// them `memcmp` (a `dataSize` alone matches every account of that
    /// size); a reply over 1 MiB is refused, so add `dataSlice` when you can.
    pub async fn program_accounts(&self, program_id: &str, config: Value) -> Result<Value> {
        self.read("getProgramAccounts", json!([program_id, config]))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::fake;
    use super::*;
    use crate::testing::ready;

    #[test]
    fn helpers_send_their_method_params_and_view() {
        let owner = "0x00000000219ab540356cBB839Cbe05303d7705Fa";
        fake::evm(
            8453,
            View::Staged(vec![3]),
            "eth_getBalance",
            json!([owner, "latest"]),
            Ok(json!("0x10")),
        );
        let balance = ready(evm(8453).at(View::Staged(vec![3])).balance(owner)).unwrap();
        assert_eq!(balance, json!("0x10"));
        let key = "So11111111111111111111111111111111111111112";
        fake::svm(
            "devnet",
            "getAccountInfo",
            json!([key, { "encoding": "base64" }]),
            json!({ "value": null }),
        );
        assert_eq!(
            ready(svm("devnet").account(key)).unwrap(),
            json!({ "value": null })
        );
        fake::done();
    }

    #[test]
    fn svm_reads_ask_for_v1_transactions() {
        let sig = "5VERv8NMvzbJMEkV8xnrLkEaWRtSz9CosKDYjCJjBRnbJLgp8uirBgmQpjKhoR4tjF3ZpRzrFmBV6UjKdiSZkQUW";
        let cluster = svm("mainnet-beta");
        fake::svm(
            "mainnet-beta",
            "getTransaction",
            json!([sig, { "encoding": "base64", "maxSupportedTransactionVersion": 1 }]),
            json!(null),
        );
        ready(cluster.transaction_base64(sig)).unwrap();
        // The caller's block config keeps its keys and gains the version.
        fake::svm(
            "mainnet-beta",
            "getBlock",
            json!([7, {
                "transactionDetails": "signatures",
                "rewards": false,
                "maxSupportedTransactionVersion": 1
            }]),
            json!({ "signatures": [] }),
        );
        let config = json!({ "transactionDetails": "signatures", "rewards": false });
        ready(cluster.block(7, config)).unwrap();
        fake::svm("mainnet-beta", "getSlot", json!([]), json!(300_000_000));
        assert_eq!(ready(cluster.slot()).unwrap(), 300_000_000);
        fake::done();
    }
}
