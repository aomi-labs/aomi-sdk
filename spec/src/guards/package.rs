//! A package's guard data (GUARDS §3): the tables of its `guards.json`, and
//! what the registry compiles from its `[contracts]` section (D6): each write
//! a row with its checks and the package's own Rust guard, if it names one.
//! [`PackageGuards::parse`] reads a `guards.json`, which has tables only;
//! [`PackageGuards::validate`] is the one check, run at build and publish.
use std::collections::{BTreeMap, BTreeSet};

use alloy_primitives::Address;
use serde::{Deserialize, Serialize};

use super::svm::SvmAction;
use super::table::TableRules;
use super::{Catalogue, SupportedAction};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageGuards {
    /// [`PackageGuards::COMPILED`] on what `[contracts]` compiles to; a
    /// `guards.json` has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    #[serde(default)]
    pub tables: Vec<GuardTable>,
    /// `[contracts]` EVM writes, each with its checks and native-value
    /// policy. In a chat where the release is verified they add to the
    /// catalogue at their deployment and selector, and vouch for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<SupportedAction>,
    /// `[contracts]` Solana instructions by cluster, the same way.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub instructions: BTreeMap<String, Vec<SvmAction>>,
    /// The token approvals `[contracts]` declares. In a chat where the release
    /// is verified each adds its pair to the known spenders, and limits no
    /// other approval.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spenders: Vec<Spender>,
}

/// A contract that may be approved for a token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Spender {
    pub chain_id: u64,
    pub spender: Address,
    pub standard: TokenStandard,
    /// `None`: any ERC-20 the catalogue knows on the chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<Address>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenStandard {
    Erc20,
    Erc721,
    Erc1155,
}

/// Rules over the contracts, programs and typed-data domains a table
/// declares. A table keys an operation only when the operation touches one of
/// them; an empty allowed list means every declared name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuardTable {
    pub id: String,
    #[serde(default)]
    pub action: TableAction,
    #[serde(default)]
    pub evm: Option<EvmGuard>,
    #[serde(default)]
    pub svm: Option<SvmGuard>,
    #[serde(default)]
    pub typed_data: Option<TypedDataGuard>,
}

/// What a broken rule does: Block gives a `package_deny` finding, which
/// blocks in every mode; Warn gives a warning.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TableAction {
    #[default]
    Block,
    Warn,
}

impl TableAction {
    pub fn is_block(&self) -> bool {
        *self == Self::Block
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvmGuard {
    /// Named contracts: `"ROUTER" -> "0x…"`.
    #[serde(default)]
    pub contracts: BTreeMap<String, String>,
    /// Named selectors: 4-byte `0x` hex or a canonical signature
    /// (`"deposit()"`).
    #[serde(default)]
    pub selectors: BTreeMap<String, String>,
    #[serde(default)]
    pub allowed_contracts: Vec<String>,
    #[serde(default)]
    pub allowed_selectors: Vec<String>,
    /// Empty means every chain.
    #[serde(default)]
    pub chain_ids: Vec<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SvmGuard {
    /// Named programs: `"ROUTER" -> base58 id`.
    #[serde(default)]
    pub program_ids: BTreeMap<String, String>,
    /// Named discriminators: 8-byte `0x` hex or an Anchor instruction name.
    #[serde(default)]
    pub discriminators: BTreeMap<String, String>,
    #[serde(default)]
    pub allowed_programs: Vec<String>,
    #[serde(default)]
    pub allowed_discriminators: Vec<String>,
    /// Empty means every cluster.
    #[serde(default)]
    pub clusters: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedDataGuard {
    pub domains: Vec<TypedDataDomain>,
    /// Empty means every primary type.
    #[serde(default)]
    pub allowed_primary_types: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedDataDomain {
    pub chain_id: u64,
    pub verifying_contract: String,
}

impl TypedDataDomain {
    /// An EIP-712 domain `chainId`: a number, or a decimal or `0x` hex
    /// string. Tables and the package signature check read it the same way.
    pub fn chain(value: &serde_json::Value) -> Option<u64> {
        aomi_sandbox::SignatureDomain::chain(value)
    }
}

impl PackageGuards {
    /// The format of compiled rows: publisher-qualified guard ids.
    pub const COMPILED: u32 = 1;

    /// `guards.json` checked: unique table ids and tables that resolve.
    /// Writes, instructions and spenders come only from `[contracts]`.
    pub fn parse(bytes: &[u8], catalogue: &dyn Catalogue) -> anyhow::Result<Self> {
        let guards: Self = serde_json::from_slice(bytes)?;
        anyhow::ensure!(
            guards.version.is_none()
                && guards.writes.is_empty()
                && guards.instructions.is_empty()
                && guards.spenders.is_empty(),
            "guards.json has tables only"
        );
        guards.validate(catalogue)?;
        Ok(guards)
    }

    /// The stored guards of a release of `package` (`<publisher>/<name>`).
    /// What `[contracts]` compiles to, alone or beside a `guards.json`, must be
    /// this build's format, each row's guard id under the package id: rows
    /// compiled before fail closed until the release is published again. A
    /// release stored before contract 2.6 has an `evaluators` list, which names
    /// nothing any more.
    pub fn stored(
        mut value: serde_json::Value,
        envelope: &serde_json::Value,
        package: &str,
    ) -> anyhow::Result<Self> {
        if let Some(fields) = value.as_object_mut() {
            fields.remove("evaluators");
        }
        let guards: Self = serde_json::from_value(value)?;
        let compiled = !envelope["contracts"].is_null() && envelope["guards"].is_null();
        let rows = !(guards.writes.is_empty() && guards.instructions.is_empty());
        let prefix = format!("{package}/");
        let mut ids = (guards.writes.iter().map(|row| &row.guard_id)).chain(
            guards
                .instructions
                .values()
                .flatten()
                .map(|row| &row.guard_id),
        );
        anyhow::ensure!(
            !(compiled || rows)
                || (guards.version == Some(Self::COMPILED)
                    && ids.all(|id| id.starts_with(&prefix))),
            "guards compiled from [contracts] by an older build; publish the release again"
        );
        Ok(guards)
    }

    pub fn validate(&self, catalogue: &dyn Catalogue) -> anyhow::Result<()> {
        catalogue.load()?;
        let mut ids = BTreeSet::new();
        for table in &self.tables {
            anyhow::ensure!(
                !table.id.is_empty() && ids.insert(&table.id),
                "table id {:?} is empty or repeated",
                table.id
            );
            TableRules::new(table).map_err(|e| anyhow::anyhow!("table {}: {e}", table.id))?;
        }
        // A write carries its function and checks, and not the recipient
        // words only the catalogue may say.
        anyhow::ensure!(
            self.writes.iter().all(|row| {
                row.recipient_words.is_empty()
                    && row.checks.as_ref().zip(row.function.as_ref()).is_some_and(
                        |(checks, function)| checks.iter().all(|c| c.arg < function.inputs.len()),
                    )
            }),
            "a write needs its function and checks, and only those"
        );
        SupportedAction::check_rows(&self.writes)?;
        anyhow::ensure!(
            (self.spenders.iter()).all(|s| s.token.is_some() || s.standard == TokenStandard::Erc20),
            "only an ERC-20 spender may leave its token out"
        );
        // An instruction checks signers and token owners: what it creates,
        // who owns that and counterparties are catalogue evidence.
        for (cluster, rows) in &self.instructions {
            anyhow::ensure!(
                !cluster.is_empty()
                    && rows.iter().all(|row| {
                        row.counterparties.is_empty()
                            && row.creates.is_empty()
                            && row.created_owner.is_none()
                            && row.created_accounts.is_empty()
                            && !row.setup
                    }),
                "an instruction checks signers and token owners only"
            );
            SvmAction::check_rows(rows)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Rows `[contracts]` compiled beside a `guards.json` are held to this
    /// build's format, as they are alone; a release stored before contract 2.6 still
    /// reads.
    #[test]
    fn rows_beside_a_guards_json_must_be_this_builds() {
        let envelope = json!({"contracts": {"descriptor": "d", "interfaces": {}, "chains": []}, "guards": "guards.json"});
        let row = json!({
            "protocol": "aomi/bridge", "action": "send", "chainId": 1,
            "target": "0x1111111111111111111111111111111111111111",
            "selector": "12345678", "minWords": 1, "recipientWords": [],
            "skillId": "aomi/bridge", "guardId": "aomi/bridge/diamond",
        });
        let old = json!([{ "id": "evm/lifi" }]);
        let stored = |guards| PackageGuards::stored(guards, &envelope, "aomi/bridge");
        assert!(stored(json!({"evaluators": old})).is_ok());
        assert!(stored(json!({"version": 1, "evaluators": old, "writes": [row.clone()]})).is_ok());
        assert!(stored(json!({"evaluators": old, "writes": [row]})).is_err());
        let file = json!({ "evaluators": old }).to_string();
        assert!(PackageGuards::parse(file.as_bytes(), &crate::LocalCatalogue).is_err());
    }
}
