//! Package guard tables resolved to bytes (GUARDS §3). A table keys an EVM
//! operation by chain and target, a Solana instruction by program (and
//! cluster), and typed data by domain. On a keyed operation a contract,
//! function, program, discriminator or primary type outside the allowed lists
//! breaks the table. Tables never vouch. The host evaluates [`TableRules`].
use std::collections::BTreeMap;

use alloy_primitives::{Address, keccak256};

use super::package::GuardTable;

/// A table's rules resolved to bytes.
#[derive(Debug, Clone)]
pub struct TableRules {
    pub evm: Option<EvmRule>,
    pub svm: Option<SvmRule>,
    pub typed_data: Option<TypedRule>,
}

#[derive(Debug, Clone)]
pub struct EvmRule {
    pub chain_ids: Vec<u64>,
    pub contracts: Vec<Address>,
    pub allowed_contracts: Vec<Address>,
    /// Empty: every function.
    pub allowed_selectors: Vec<[u8; 4]>,
}

#[derive(Debug, Clone)]
pub struct SvmRule {
    pub clusters: Vec<String>,
    pub programs: Vec<String>,
    pub allowed_programs: Vec<String>,
    /// Empty: every instruction.
    pub allowed_discriminators: Vec<[u8; 8]>,
}

#[derive(Debug, Clone)]
pub struct TypedRule {
    pub domains: Vec<(u64, Address)>,
    pub allowed_primary_types: Vec<String>,
}

impl TableRules {
    /// Resolves `table`: at least one family of rules, every name declared,
    /// and contracts or programs to key on.
    pub fn new(table: &GuardTable) -> anyhow::Result<Self> {
        anyhow::ensure!(
            table.evm.is_some() || table.svm.is_some() || table.typed_data.is_some(),
            "declares no evm, svm or typed_data rules"
        );
        let evm = table
            .evm
            .as_ref()
            .map(|evm| {
                anyhow::Ok(EvmRule {
                    chain_ids: evm.chain_ids.clone(),
                    contracts: resolve(&[], &evm.contracts, address)?,
                    allowed_contracts: resolve(&evm.allowed_contracts, &evm.contracts, address)?,
                    allowed_selectors: resolve(&evm.allowed_selectors, &evm.selectors, selector)?,
                })
            })
            .transpose()?;
        let svm = table
            .svm
            .as_ref()
            .map(|svm| {
                anyhow::Ok(SvmRule {
                    clusters: svm.clusters.clone(),
                    programs: resolve(&[], &svm.program_ids, program)?,
                    allowed_programs: resolve(&svm.allowed_programs, &svm.program_ids, program)?,
                    allowed_discriminators: resolve(
                        &svm.allowed_discriminators,
                        &svm.discriminators,
                        discriminator,
                    )?,
                })
            })
            .transpose()?;
        let typed_data = table
            .typed_data
            .as_ref()
            .map(|typed| {
                anyhow::ensure!(!typed.domains.is_empty(), "typed_data declares no domains");
                anyhow::Ok(TypedRule {
                    domains: typed
                        .domains
                        .iter()
                        .map(|d| Ok((d.chain_id, address(&d.verifying_contract)?)))
                        .collect::<anyhow::Result<_>>()?,
                    allowed_primary_types: typed.allowed_primary_types.clone(),
                })
            })
            .transpose()?;
        anyhow::ensure!(
            evm.as_ref().is_none_or(|rule| !rule.contracts.is_empty())
                && svm.as_ref().is_none_or(|rule| !rule.programs.is_empty()),
            "declares no contracts or programs to key on"
        );
        Ok(Self {
            evm,
            svm,
            typed_data,
        })
    }
}

/// The values `keys` names in `declared`; no keys means every declared one.
fn resolve<T>(
    keys: &[String],
    declared: &BTreeMap<String, String>,
    parse: fn(&str) -> anyhow::Result<T>,
) -> anyhow::Result<Vec<T>> {
    let keys: Vec<&String> = if keys.is_empty() {
        declared.keys().collect()
    } else {
        keys.iter().collect()
    };
    keys.into_iter()
        .map(|key| {
            let raw = declared
                .get(key)
                .ok_or_else(|| anyhow::anyhow!("`{key}` is not declared"))?;
            parse(raw).map_err(|e| anyhow::anyhow!("`{key}`: {e}"))
        })
        .collect()
}

fn address(value: &str) -> anyhow::Result<Address> {
    anyhow::ensure!(value.starts_with("0x"), "`{value}` is not a 0x address");
    Ok(value.parse()?)
}

/// 4-byte `0x` hex, or a canonical signature hashed to its selector.
fn selector(value: &str) -> anyhow::Result<[u8; 4]> {
    if let Some(hex) = value.strip_prefix("0x") {
        return <[u8; 4]>::try_from(hex::decode(hex)?)
            .map_err(|_| anyhow::anyhow!("`{value}` is not a 4-byte selector"));
    }
    anyhow::ensure!(
        value.contains('(') && value.ends_with(')') && !value.contains(char::is_whitespace),
        "`{value}` is neither 0x hex nor a canonical signature"
    );
    Ok(keccak256(value)[..4].try_into()?)
}

/// 8-byte `0x` hex, or an Anchor instruction name: `sha256("global:<name>")`.
fn discriminator(value: &str) -> anyhow::Result<[u8; 8]> {
    use sha2::{Digest, Sha256};
    if let Some(hex) = value.strip_prefix("0x") {
        return <[u8; 8]>::try_from(hex::decode(hex)?)
            .map_err(|_| anyhow::anyhow!("`{value}` is not an 8-byte discriminator"));
    }
    anyhow::ensure!(
        !value.is_empty()
            && value
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
        "`{value}` is neither 0x hex nor an Anchor instruction name"
    );
    Ok(Sha256::digest(format!("global:{value}"))[..8].try_into()?)
}

/// A program id in canonical base58.
pub fn program(value: &str) -> anyhow::Result<String> {
    let bytes = bs58::decode(value).into_vec()?;
    anyhow::ensure!(bytes.len() == 32, "`{value}` is not a 32-byte program id");
    Ok(bs58::encode(bytes).into_string())
}
