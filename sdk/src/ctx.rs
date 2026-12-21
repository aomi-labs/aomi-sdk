//! Typed reads of the WIT `call-context`.

use serde::de::DeserializeOwned;

use crate::{Ctx, Family, Result, Wallet, err};

/// The continuation of a `sign` outcome or a prepared transaction's follow-up,
/// with the package's state parsed back into its own type.
#[derive(Clone, Debug)]
pub struct Continuation<T> {
    pub commit_id: String,
    /// The state passed to [`crate::Outcome::then`].
    pub state: T,
    /// A confirmed signature request: EVM 0x hex, SVM base64.
    pub signature: Option<String>,
    /// A confirmed transaction commit: its hash or signature.
    pub tx_hash: Option<String>,
    /// "awaiting", "signed", "broadcast", "confirmed", "rejected", "expired" or "failed".
    pub commit_state: String,
    /// The staged transaction of a batch the follow-up belongs to.
    pub source_tx_id: Option<String>,
}

impl Ctx {
    /// Public details of this owner's package wallet. A lookup never creates a key.
    pub fn managed_wallet(
        &self,
        reason: crate::Purpose,
        network: &str,
        account: Option<String>,
        options: String,
    ) -> Result<Option<crate::Binding>> {
        #[cfg(target_arch = "wasm32")]
        use crate::bindings::aomi::package::managed_wallet::resolve;
        #[cfg(not(target_arch = "wasm32"))]
        use crate::testing::host::managed_wallet as resolve;
        resolve(reason, network, account.as_deref(), &options).map_err(|e| err(&e.code, e.message))
    }

    /// The wallet of `family` in scope for this call; at most one per family.
    pub fn wallet(&self, family: Family) -> Option<&Wallet> {
        self.wallets.iter().find(|w| w.family == family)
    }

    /// The continuation the host resolved for this call. Fails when the call
    /// has none or its state does not parse as `T`.
    pub fn continuation<T: DeserializeOwned>(&self) -> Result<Continuation<T>> {
        let c = self
            .continuation
            .as_ref()
            .ok_or_else(|| err("continuation_invalid", "this call has no continuation"))?;
        let state = serde_json::from_str(&c.state)
            .map_err(|e| err("continuation_invalid", format!("state: {e}")))?;
        Ok(Continuation {
            commit_id: c.commit_id.clone(),
            state,
            signature: c.signature.clone(),
            tx_hash: c.tx_hash.clone(),
            commit_state: c.commit_state.clone(),
            source_tx_id: c.source_tx_id.clone(),
        })
    }

    /// The signed transaction payload (base64 for SVM, 0x hex for EVM) of this
    /// call's resolved venue-broadcast commit when it is awaiting broadcast.
    /// Returns `Ok(None)` for non-venue commits or commits in other states.
    pub fn signed_transaction(&self) -> Result<Option<String>> {
        if self.continuation.is_none() {
            return Err(err("continuation_invalid", "this call has no continuation"));
        }
        #[cfg(target_arch = "wasm32")]
        {
            crate::bindings::aomi::package::continuation::signed_transaction()
                .map_err(|e| err(&e.code, e.message))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::testing::host::signed_transaction().map_err(|e| err(&e.code, e.message))
        }
    }
}
