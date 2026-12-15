//! Solana rows: each bound to an exact program and dispatch prefix.
use serde::{Deserialize, Serialize};

/// One instruction a descriptor recognises, with the account positions its
/// checks bind (resolved from IDL account names at build time).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SvmAction {
    pub protocol: String,
    pub action: String,
    pub program_id: String,
    /// Hex dispatch prefix; empty matches every instruction of the program.
    pub discriminator: String,
    /// Accounts that must be the fee payer.
    pub user_signers: Vec<usize>,
    /// Token accounts the fee payer must own.
    pub user_token_accounts: Vec<usize>,
    /// Destinations no check can verify (a token transfer's recipient).
    pub counterparties: Vec<usize>,
    /// Accounts the instruction creates, and the owner of a token account
    /// it creates.
    pub creates: Vec<usize>,
    pub created_owner: Option<usize>,
    /// It applies only to accounts created in the same transaction.
    pub created_accounts: Vec<usize>,
    /// Setup never reduces coverage.
    pub setup: bool,
    pub guard_id: String,
    /// A `verify` instruction: the builtin evaluator (`svm/<protocol>`) it
    /// adds to, and only where that evaluator's row matches the instruction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
}

impl SvmAction {
    /// Whether it is `program_id`'s and its dispatch prefix starts `data`.
    pub fn matches(&self, program_id: &str, data: &[u8]) -> bool {
        self.program_id == program_id
            && hex::decode(&self.discriminator).is_ok_and(|prefix| data.starts_with(&prefix))
    }

    /// All applicable rows in dispatch order. A shorter prefix may still
    /// apply when the more specific row requires a newly created account.
    pub fn candidates<'a>(rows: &'a [Self], program: &str, data: &[u8]) -> Vec<&'a Self> {
        let mut matches: Vec<_> = rows
            .iter()
            .filter(|row| row.matches(program, data))
            .collect();
        matches.sort_by_key(|row| std::cmp::Reverse(row.discriminator.len()));
        matches
    }

    /// The checks every set of rows meets: one row per program and
    /// discriminator, a 32-byte program id, a hex discriminator (empty only
    /// on a setup row) and a guard id.
    pub fn check_rows(actions: &[Self]) -> anyhow::Result<()> {
        let mut keys = std::collections::HashSet::new();
        for action in actions {
            anyhow::ensure!(
                keys.insert((
                    &action.program_id,
                    action.discriminator.to_ascii_lowercase()
                )),
                "guard_registry_duplicate"
            );
            anyhow::ensure!(
                bs58::decode(&action.program_id)
                    .into_vec()
                    .is_ok_and(|key| key.len() == 32)
                    && hex::decode(&action.discriminator).is_ok()
                    && (action.setup || !action.discriminator.is_empty())
                    && !action.guard_id.is_empty(),
                "guard_registry_descriptor_invalid"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_preserves_shorter_fallbacks_and_program_scope() {
        let row = |program: &str, prefix: &str| -> SvmAction {
            serde_json::from_value(serde_json::json!({
                "programId": program, "discriminator":prefix, "setup":prefix.is_empty(),
                "protocol":"test","action":"test","guardId":"test",
                "userSigners":[],"userTokenAccounts":[],"counterparties":[],
                "creates":[],"createdAccounts":[]
            }))
            .unwrap()
        };
        let rows = [
            row("p", ""),
            row("q", "ff"),
            row("p", "ff"),
            row("p", "FF0102030405060708"),
        ];
        let data = [255, 1, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(
            SvmAction::candidates(&rows, "p", &data),
            [&rows[3], &rows[2], &rows[0]]
        );
        assert_eq!(
            SvmAction::candidates(&rows, "p", &data[..8]),
            [&rows[2], &rows[0]]
        );
        assert!(SvmAction::candidates(&rows, "r", &data).is_empty());
    }
}
