//! `onchain add`: one trimmed interface file per contract (D3), an ABI on
//! EVM and an IDL on Solana, from a file or from Aomi's contract lookup
//! (D14), and an `[onchain.<label>]` stub beside it (D2) with the checks the
//! ABI names suggest, as comments the author confirms.

use std::collections::BTreeMap;
use std::path::Path;

use alloy_json_abi::{JsonAbi, StateMutability};
use aomi_idl::Idl;
use aomi_sandbox::Family;
use aomi_spec::vocabulary::{canonical_chain, wildcard};
use aomi_spec::{CHAINS, Contract, PackageManifest};
use serde_json::{Value, json};
use toml_edit::{DocumentMut, Item};

use crate::Refusal;

/// Argument names that receive money: they must be the person's wallet. The
/// host's generic EVM evaluator reads the same names.
const RECIPIENTS: [&str; 5] = ["onBehalfOf", "receiver", "recipient", "to", "beneficiary"];

/// A contract's interface as written to the package.
pub enum Interface {
    Abi(Value),
    Idl(Value),
}

impl Interface {
    /// An ABI is a JSON array, trimmed to its functions, or the
    /// human-readable lines a lookup shows the model; an IDL is an object
    /// with `instructions`.
    pub fn file(value: Value) -> Result<Self, Refusal> {
        let value = match value.as_array() {
            Some(lines) if !lines.is_empty() && lines.iter().all(Value::is_string) => {
                let lines = lines.iter().filter_map(Value::as_str);
                let abi = JsonAbi::parse(lines).map_err(|e| invalid(format!("ABI: {e}")))?;
                serde_json::to_value(abi).expect("an ABI serializes")
            }
            _ => value,
        };
        match value {
            Value::Array(items) => {
                let functions: Vec<_> = items
                    .into_iter()
                    .filter(|item| item["type"] == "function")
                    .collect();
                if functions.is_empty() {
                    return Err(invalid("the ABI has no functions"));
                }
                Ok(Self::Abi(Value::Array(functions)))
            }
            Value::Object(map) if map.contains_key("instructions") => {
                Ok(Self::Idl(Value::Object(map)))
            }
            _ => Err(invalid(
                "expected an ABI (a JSON array) or an IDL (an object with instructions)",
            )),
        }
    }

    /// The answer of Aomi's lookup, `{contracts: [{abi, address, chain_id}]}`
    /// from `evm_get_contract` or `{programs: [{idl, program_id, cluster}]}`
    /// from `svm_get_program`, naming exactly one; with its deployment when
    /// the chain is one `aomi.toml` names.
    pub fn lookup(value: Value) -> Result<(Self, Option<(String, String)>), Refusal> {
        let (rows, key) = match (value["contracts"].as_array(), value["programs"].as_array()) {
            (Some(rows), _) => (rows, "abi"),
            (None, Some(rows)) => (rows, "idl"),
            (None, None) => return Err(invalid("not a contract or program lookup answer")),
        };
        let [row] = rows.as_slice() else {
            return Err(invalid(format!(
                "the lookup names {} contracts; look up one address",
                rows.len()
            )));
        };
        let deployment = match key {
            "abi" => CHAINS
                .iter()
                .find(|(_, _, id)| id.is_some() && *id == row["chain_id"].as_u64())
                .map(|(chain, ..)| *chain)
                .zip(row["address"].as_str()),
            _ => matches!(
                row["cluster"].as_str(),
                None | Some("mainnet-beta" | "mainnet")
            )
            .then_some("solana")
            .zip(row["program_id"].as_str()),
        };
        let deployment = deployment.map(|(chain, address)| (chain.to_owned(), address.to_owned()));
        Ok((Self::file(row[key].clone())?, deployment))
    }

    /// Writes the interface file under `package` and appends an
    /// `[onchain.<label>]` stub with `address` to its `aomi.toml`, adding the
    /// chains to `[package] chains` when it lists them (else they follow from
    /// the address keys, D19). Returns the file's path and the function or
    /// instruction names.
    pub fn add(
        &self,
        package: &Path,
        label: &str,
        mut address: BTreeMap<String, String>,
    ) -> Result<Value, Refusal> {
        let named = !label.is_empty()
            && label != "wallet"
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !named {
            return Err(Refusal::new(
                "label_invalid",
                format!("label {label:?} is not [a-z0-9-], or is wallet"),
            ));
        }
        let manifest = package.join("aomi.toml");
        let text = std::fs::read_to_string(&manifest).map_err(|_| {
            Refusal::new(
                "not_a_package",
                format!("{} has no aomi.toml", package.display()),
            )
        })?;
        let mut doc: DocumentMut = text
            .parse()
            .map_err(|e| Refusal::new("manifest_invalid", format!("aomi.toml: {e}")))?;
        if doc.get("onchain").and_then(|t| t.get(label)).is_some() {
            return Err(Refusal::new(
                "label_exists",
                format!("[onchain.{label}] is already in aomi.toml"),
            ));
        }
        let (dir, family, json, writes, proposals) = match self {
            Self::Abi(value) => {
                let abi: JsonAbi = serde_json::from_value(value.clone())
                    .map_err(|e| invalid(format!("ABI: {e}")))?;
                let (writes, proposals) = propose_abi(&abi);
                ("abi", Family::Evm, value, writes, proposals)
            }
            Self::Idl(value) => {
                let idl =
                    Idl::from_value(value.clone()).map_err(|e| invalid(format!("IDL: {e}")))?;
                if address.is_empty()
                    && let Some(program) = &idl.address
                {
                    address.insert("solana".into(), program.clone());
                }
                let (writes, proposals) = propose_idl(&idl);
                ("idl", Family::Svm, value, writes, proposals)
            }
        };
        if address.is_empty() {
            return Err(Refusal::new(
                "address_missing",
                "no deployment: pass --address <chain>=<address>",
            ));
        }
        if let Some(chain) = address
            .keys()
            .find(|c| !CHAINS.iter().any(|(name, f, _)| name == c && *f == family))
        {
            return Err(Refusal::new(
                "chain_invalid",
                format!("{chain} is not a known {dir} chain name"),
            ));
        }
        add_chains(&mut doc, &address, family)?;
        let text = doc.to_string() + &stub(label, &address, &writes, &proposals);
        PackageManifest::parse_in(&text, &|path| std::fs::read(package.join(path)).ok())
            .map_err(|e| Refusal::new("manifest_invalid", e.message))?;

        let path = format!("{dir}/{label}.json");
        let file = package.join(&path);
        let json = serde_json::to_string_pretty(json).expect("a JSON value serializes") + "\n";
        std::fs::create_dir_all(package.join(dir))
            .and_then(|()| std::fs::write(&file, json))
            .map_err(|e| Refusal::io(&file, e))?;
        std::fs::write(&manifest, text).map_err(|e| Refusal::io(&manifest, e))?;
        Ok(
            json!({ "label": label, "kind": dir, "path": path, "names": writes, "address": address }),
        )
    }
}

/// Adds each chain a listed `[package] chains` does not cover yet, by name
/// or by its family wildcard.
fn add_chains(
    doc: &mut DocumentMut,
    address: &BTreeMap<String, String>,
    family: Family,
) -> Result<(), Refusal> {
    let package = doc
        .get_mut("package")
        .and_then(Item::as_table_mut)
        .ok_or_else(|| Refusal::new("manifest_invalid", "aomi.toml has no [package]"))?;
    let Some(chains) = package.get_mut("chains") else {
        return Ok(());
    };
    let chains = chains
        .as_array_mut()
        .ok_or_else(|| Refusal::new("manifest_invalid", "[package] chains is not an array"))?;
    for chain in address.keys() {
        if !chains.iter().any(|c| {
            c.as_str() == Some(chain.as_str())
                || c.as_str().map(canonical_chain) == Some(wildcard(family))
        }) {
            chains.push(chain.as_str());
        }
    }
    Ok(())
}

/// The ABI's writes (non-view functions, by name or by signature when
/// overloaded) and a check line for each with recipients, but a token's
/// transfers, which pay anyone.
fn propose_abi(abi: &JsonAbi) -> (Vec<String>, Vec<String>) {
    let mut writes = Vec::new();
    let mut proposals = Vec::new();
    for function in abi.functions() {
        if matches!(
            function.state_mutability,
            StateMutability::View | StateMutability::Pure
        ) {
            continue;
        }
        let name = match abi.function(&function.name).map(Vec::len) {
            Some(1) => function.name.clone(),
            _ => function.signature(),
        };
        let checks: Vec<_> = function
            .inputs
            .iter()
            .filter(|p| p.ty == "address" && RECIPIENTS.contains(&p.name.as_str()))
            .map(|p| format!("{} = \"$wallet\"", p.name))
            .collect();
        let transfer = [
            "transfer(address,uint256)",
            "transferFrom(address,address,uint256)",
        ]
        .contains(&function.signature().as_str());
        if !checks.is_empty() && !transfer {
            proposals.push(format!("{} = {{ {} }}", key(&name), checks.join(", ")));
        }
        writes.push(name);
    }
    (writes, proposals)
}

/// The IDL's instructions and a check line for each whose signer or
/// recipient-like accounts must be the wallet.
fn propose_idl(idl: &Idl) -> (Vec<String>, Vec<String>) {
    let mut proposals = Vec::new();
    for instruction in &idl.instructions {
        let checks: Vec<_> = instruction
            .accounts
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| {
                let name = a["name"].as_str().unwrap_or_default();
                a["signer"] == true
                    || a["isSigner"] == true
                    || name.ends_with("_to")
                    || ["recipient", "destination", "beneficiary", "receiver"]
                        .iter()
                        .any(|r| name.contains(r))
            })
            .filter_map(|a| a["name"].as_str())
            .map(|name| format!("{name} = \"$wallet\""))
            .collect();
        if !checks.is_empty() {
            proposals.push(format!(
                "{} = {{ {} }}",
                key(&instruction.name),
                checks.join(", ")
            ));
        }
    }
    let writes = idl.instructions.iter().map(|i| i.name.clone()).collect();
    (writes, proposals)
}

/// A TOML key: bare when it can be, else quoted.
fn key(name: &str) -> String {
    if name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        name.to_owned()
    } else {
        format!("{name:?}")
    }
}

/// The `[onchain.<label>]` table: the deployments, and the proposed writes
/// and checks as comments.
fn stub(
    label: &str,
    address: &BTreeMap<String, String>,
    writes: &[String],
    proposals: &[String],
) -> String {
    let writes: Vec<_> = writes.iter().map(|w| format!("{w:?}")).collect();
    let mut stub = format!(
        "\n{}# Proposed by aomi build onchain add: uncomment the writes this package\n# stages and the money checks you confirm.\n# write = [{}]\n",
        Contract::reference(label, address),
        writes.join(", ")
    );
    if !proposals.is_empty() {
        stub += &format!("#\n# [onchain.{label}.check]\n");
        for line in proposals {
            stub += &format!("# {line}\n");
        }
    }
    stub
}

fn invalid(message: impl Into<String>) -> Refusal {
    Refusal::new("interface_invalid", message)
}
