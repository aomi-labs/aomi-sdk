//! `contracts add`: one trimmed interface file per contract (D3), an ABI on
//! EVM and an IDL on Solana, from a file or from Aomi's contract lookup
//! (D14), and a `[contracts.<label>]` stub beside it (D2) with the checks the
//! ABI names suggest, as comments the author confirms.

use std::collections::BTreeMap;
use std::path::Path;

use alloy_json_abi::{JsonAbi, StateMutability};
use aomi_idl::Idl;
use aomi_sandbox::Family;
use aomi_spec::vocabulary::{canonical_chain, wildcard};
use aomi_spec::{CHAINS, PackageManifest};
use serde_json::{Value, json};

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
    /// An ABI is a JSON array, trimmed to its functions and events, or the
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
                if !items.iter().any(|item| item["type"] == "function") {
                    return Err(invalid("the ABI has no functions"));
                }
                // Events stay: `portfolio.watch` names them.
                let kept: Vec<_> = items
                    .into_iter()
                    .filter(|item| item["type"] == "function" || item["type"] == "event")
                    .collect();
                Ok(Self::Abi(Value::Array(kept)))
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
    /// `[contracts.<label>]` stub with `address` to its `aomi.toml`, adding the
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
        let manifest = package.join("aomi.yaml");
        let text = std::fs::read_to_string(&manifest).map_err(|_| {
            Refusal::new(
                "not_a_package",
                format!("{} has no aomi.yaml", package.display()),
            )
        })?;
        let node = aomi_spec::yaml::load(&text)
            .map_err(|e| Refusal::new("manifest_invalid", format!("aomi.yaml: {e}")))?;
        if node.get("contracts").and_then(|c| c.get(label)).is_some() {
            return Err(Refusal::new(
                "label_exists",
                format!("contracts.{label} is already in aomi.yaml"),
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
        let text = add_chains(&text, &address, family)?;
        let text = insert_contract(&text, label, &format!("{dir}/{label}.json"), &address)
            + &stub(label, &writes, &proposals);
        PackageManifest::parse(&text).map_err(|e| Refusal::new("manifest_invalid", e.message))?;

        let cargo = package.join("Cargo.toml");
        if family == Family::Evm && cargo.is_file() {
            let original = std::fs::read_to_string(&cargo).map_err(|e| Refusal::io(&cargo, e))?;
            let updated = crate::scaffold::enable_evm(&original)?;
            if updated != original {
                std::fs::write(&cargo, updated).map_err(|e| Refusal::io(&cargo, e))?;
            }
        }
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

/// Adds each chain a listed `package.chains` (written on one line) does not
/// cover yet, by name or by its family wildcard.
fn add_chains(
    text: &str,
    address: &BTreeMap<String, String>,
    family: Family,
) -> Result<String, Refusal> {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        match line
            .strip_prefix("  chains: [")
            .and_then(|l| l.strip_suffix(']'))
        {
            Some(list) => {
                let mut chains: Vec<String> = (list.split(','))
                    .map(|c| c.trim().trim_matches('"').to_owned())
                    .filter(|c| !c.is_empty())
                    .collect();
                for chain in address.keys() {
                    let covered = chains
                        .iter()
                        .any(|c| c == chain || canonical_chain(c) == wildcard(family));
                    if !covered {
                        chains.push(chain.clone());
                    }
                }
                let quoted: Vec<String> = (chains.iter())
                    .map(|c| match c.contains(':') {
                        true => format!("{c:?}"),
                        false => c.clone(),
                    })
                    .collect();
                out += &format!("  chains: [{}]\n", quoted.join(", "));
            }
            None => {
                out += line;
                out.push('\n');
            }
        }
    }
    Ok(out)
}

/// The `contracts.<label>` entry, under an existing `contracts:` or in a
/// new section at the end; the rest of the file (comments too) unchanged.
fn insert_contract(
    text: &str,
    label: &str,
    path: &str,
    address: &BTreeMap<String, String>,
) -> String {
    let addresses: Vec<String> = (address.iter())
        .map(|(chain, a)| format!("{chain}: {a:?}"))
        .collect();
    let key = if path.starts_with("idl/") {
        "idl"
    } else {
        "abi"
    };
    let entry = format!(
        "  {label}:\n    addresses: {{ {} }}\n    {key}: {path}\n",
        addresses.join(", ")
    );
    match text.find("\ncontracts:\n") {
        Some(at) => {
            let at = at + "\ncontracts:\n".len();
            format!("{}{entry}{}", &text[..at], &text[at..])
        }
        None => format!("{}contracts:\n{entry}", text),
    }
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
            .map(|p| format!("{}: $wallet", p.name))
            .collect();
        let transfer = [
            "transfer(address,uint256)",
            "transferFrom(address,address,uint256)",
        ]
        .contains(&function.signature().as_str());
        if !checks.is_empty() && !transfer {
            proposals.push(format!("{}: {{ {} }}", key(&name), checks.join(", ")));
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
            .map(|name| format!("{name}: $wallet"))
            .collect();
        if !checks.is_empty() {
            proposals.push(format!(
                "{}: {{ {} }}",
                key(&instruction.name),
                checks.join(", ")
            ));
        }
    }
    let writes = idl.instructions.iter().map(|i| i.name.clone()).collect();
    (writes, proposals)
}

/// A YAML key: bare when it can be, else quoted.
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

/// The `[contracts.<label>]` table: the deployments, and the proposed writes
/// and checks as comments.
fn stub(label: &str, writes: &[String], proposals: &[String]) -> String {
    let mut stub = format!(
        "\n# Proposed by aomi build contracts add: the functions this package may\n# stage, with the money checks you confirm, go under the one calls: section.\n#   {label}:\n#     functions:\n"
    );
    for write in writes {
        let rule = (proposals.iter())
            .find_map(|p| p.strip_prefix(&format!("{}: ", key(write))))
            .unwrap_or("{}");
        stub += &format!("#       {}: {rule}\n", key(write));
    }
    stub
}

fn invalid(message: impl Into<String>) -> Refusal {
    Refusal::new("interface_invalid", message)
}
