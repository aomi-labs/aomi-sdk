//! EVM rows: each bound to an exact chain, deployment and selector.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupportedAction {
    pub protocol: String,
    pub action: String,
    pub chain_id: u64,
    pub target: String,
    pub selector: String,
    pub min_words: usize,
    pub recipient_words: Vec<usize>,
    pub skill_id: String,
    pub guard_id: String,
    #[serde(default)]
    pub function: Option<alloy_json_abi::Function>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment_code_hash: Option<String>,
    /// A package's `[onchain]` write (D6): checks that add to what the
    /// catalogue finds at the same deployment and selector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<ArgCheck>>,
    /// A `verify` write: the builtin evaluator (`evm/<protocol>`) it adds
    /// to, and only where that evaluator's row is the call's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
}

/// One argument a write checks: `"$wallet"` (the signer) or an exact value
/// of the argument's type; on an array, every item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArgCheck {
    pub arg: usize,
    pub expect: String,
}

impl SupportedAction {
    /// The checks every set of rows meets (a registry, a package's writes or
    /// deployments): a parsable target, one row per chain, target and
    /// selector, a non-zero code hash, a function whose selector is the
    /// row's, a 4-byte selector, a guard id, and recipient words inside the
    /// minimum.
    pub fn check_rows(actions: &[Self]) -> anyhow::Result<()> {
        let mut keys = std::collections::HashSet::new();
        for action in actions {
            action.target.parse::<alloy_primitives::Address>()?;
            anyhow::ensure!(
                keys.insert((
                    action.chain_id,
                    action.target.to_ascii_lowercase(),
                    action.selector.to_ascii_lowercase()
                )),
                "guard_registry_duplicate"
            );
            if let Some(hash) = &action.deployment_code_hash {
                anyhow::ensure!(
                    hash.parse::<alloy_primitives::B256>()? != alloy_primitives::B256::ZERO,
                    "guard_deployment_code_hash_invalid"
                );
            }
            if let Some(function) = &action.function {
                anyhow::ensure!(
                    hex::encode(function.selector()) == action.selector.to_ascii_lowercase(),
                    "guard_registry_selector_mismatch"
                );
            }
            anyhow::ensure!(
                action.chain_id > 0
                    && hex::decode(&action.selector)?.len() == 4
                    && !action.guard_id.is_empty(),
                "guard_registry_descriptor_invalid"
            );
            anyhow::ensure!(
                action
                    .recipient_words
                    .iter()
                    .all(|word| *word < action.min_words),
                "guard_registry_roles_invalid"
            );
        }
        Ok(())
    }
}

impl SupportedAction {
    /// What a package's extra deployments of builtin evaluator `evaluator`
    /// meet on their own, with no built-in rows: 1 to 128 rows, the
    /// [`check_rows`](Self::check_rows) rules, no repeated deployment and
    /// a pinned code hash on each. The host then compares each row with
    /// its built-in ones ([`Catalogue::deployments`](super::Catalogue::deployments)).
    pub fn check_deployments(evaluator: &str, rows: &[Self]) -> anyhow::Result<()> {
        anyhow::ensure!(
            !evaluator.is_empty() && !rows.is_empty() && rows.len() <= 128,
            "guard_deployment_descriptors_invalid"
        );
        Self::check_rows(rows)?;
        let mut registered = std::collections::HashSet::new();
        for row in rows {
            anyhow::ensure!(
                registered.insert((
                    row.chain_id,
                    row.target.to_ascii_lowercase(),
                    row.selector.to_ascii_lowercase()
                )),
                "guard_deployment_duplicate"
            );
            anyhow::ensure!(
                row.deployment_code_hash.is_some(),
                "guard_deployment_identity_required"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeploymentDescriptors {
    pub version: String,
    pub actions: Vec<SupportedAction>,
}
