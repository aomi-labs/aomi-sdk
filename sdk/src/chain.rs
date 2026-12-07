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
    pub async fn slot(&self) -> Result<Value> {
        self.read("getSlot", json!([])).await
    }

    /// `getBlock` with `encoding: "base64"` and `maxSupportedTransactionVersion: 1`.
    pub async fn block(&self, slot: u64) -> Result<Value> {
        self.read(
            "getBlock",
            json!([slot, { "encoding": "base64", "maxSupportedTransactionVersion": 1 }]),
        )
        .await
    }

    /// `getProgramAccounts` with caller-supplied config (`encoding`, `filters`,
    /// `dataSlice`). The host refuses a scan without at least one `memcmp`
    /// filter, so a whole program is never dumped.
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
    fn svm_v1_and_forensic_helpers_send_expected_rpc_params() {
        let sig = "5VERv8NMvzbJMEkV8xnrLkEaWRtSz9CosKDYjCJjBRnbJLgp8uirBgmQpjKhoR4tjF3ZpRzrFmBV6UjKdiSZkQUW";
        let mint = "So11111111111111111111111111111111111111112";
        let program = "TokenkegQfeYyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
        let cluster = svm("mainnet-beta");

        fake::svm(
            "mainnet-beta",
            "getTransaction",
            json!([sig, { "encoding": "json", "maxSupportedTransactionVersion": 1 }]),
            json!({ "slot": 1 }),
        );
        assert_eq!(
            ready(cluster.transaction(sig)).unwrap(),
            json!({ "slot": 1 })
        );

        fake::svm(
            "mainnet-beta",
            "getTransaction",
            json!([sig, { "encoding": "base64", "maxSupportedTransactionVersion": 1 }]),
            json!({ "transaction": ["AAAA", "base64"] }),
        );
        assert_eq!(
            ready(cluster.transaction_base64(sig)).unwrap(),
            json!({ "transaction": ["AAAA", "base64"] })
        );

        fake::svm(
            "mainnet-beta",
            "getMultipleAccounts",
            json!([[mint, program], { "encoding": "base64" }]),
            json!({ "value": [null, null] }),
        );
        assert_eq!(
            ready(cluster.multiple_accounts(&[mint, program])).unwrap(),
            json!({ "value": [null, null] })
        );

        fake::svm(
            "mainnet-beta",
            "getTokenLargestAccounts",
            json!([mint]),
            json!({ "value": [] }),
        );
        assert_eq!(
            ready(cluster.token_largest_accounts(mint)).unwrap(),
            json!({ "value": [] })
        );

        fake::svm(
            "mainnet-beta",
            "getTokenSupply",
            json!([mint]),
            json!({ "value": { "amount": "0" } }),
        );
        assert_eq!(
            ready(cluster.token_supply(mint)).unwrap(),
            json!({ "value": { "amount": "0" } })
        );

        fake::svm("mainnet-beta", "getSlot", json!([]), json!(300_000_000));
        assert_eq!(ready(cluster.slot()).unwrap(), json!(300_000_000));

        fake::svm(
            "mainnet-beta",
            "getBlock",
            json!([300_000_000u64, { "encoding": "base64", "maxSupportedTransactionVersion": 1 }]),
            json!({ "transactions": [] }),
        );
        assert_eq!(
            ready(cluster.block(300_000_000)).unwrap(),
            json!({ "transactions": [] })
        );

        let cfg = json!({
            "encoding": "base64",
            "filters": [{ "dataSize": 165 }, { "memcmp": { "offset": 0, "bytes": mint } }]
        });
        fake::svm(
            "mainnet-beta",
            "getProgramAccounts",
            json!([program, cfg]),
            json!([]),
        );
        assert_eq!(
            ready(cluster.program_accounts(program, cfg)).unwrap(),
            json!([])
        );

        fake::done();
    }
}
