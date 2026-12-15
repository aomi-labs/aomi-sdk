//! `aomi_sdk::contracts!()`: typed calls for the contracts a package's
//! `[contracts]` sections describe, read from the `generated/descriptor.json`
//! that `aomi build gen` writes.

use std::path::{Path, PathBuf};

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::quote;
use serde_json::Value;
use sha2::Digest;

/// One module per `[contracts.<label>]`, named after the label with `-` as
/// `_`: `ADDRESS`, the deployments by chain name, and on EVM the call types
/// of the writes and reads the descriptor lists (`pool::supplyCall`). The
/// argument is the package folder relative to the crate's `Cargo.toml`;
/// the crate's own folder by default.
#[proc_macro]
pub fn contracts(input: TokenStream) -> TokenStream {
    let folder = match input.is_empty() {
        true => String::new(),
        false => syn::parse_macro_input!(input as syn::LitStr).value(),
    };
    match expand(&folder) {
        Ok(tokens) => tokens.into(),
        Err(message) => syn::Error::new(Span::call_site(), message)
            .to_compile_error()
            .into(),
    }
}

/// What `package!` expands first: `contracts!()` for the crate's own folder
/// when it has a `generated/descriptor.json`, nothing otherwise.
#[doc(hidden)]
#[proc_macro]
pub fn package_contracts(_input: TokenStream) -> TokenStream {
    let present = std::env::var("CARGO_MANIFEST_DIR")
        .map(|dir| {
            PathBuf::from(dir)
                .join("generated/descriptor.json")
                .exists()
        })
        .unwrap_or(false);
    if !present {
        return TokenStream::new();
    }
    match expand("") {
        Ok(tokens) => tokens.into(),
        Err(message) => syn::Error::new(Span::call_site(), message)
            .to_compile_error()
            .into(),
    }
}

fn expand(folder: &str) -> Result<Tokens, String> {
    let crate_dir = std::env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?;
    let root = PathBuf::from(crate_dir).join(folder);
    let path = root.join("generated/descriptor.json");
    let descriptor: Value = json(&path).map_err(|e| format!("{e}; run `aomi build gen`"))?;
    // The check at publish refuses a component whose descriptor is not the
    // release's: its calls would target old contracts.
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let mark = format!("aomi-descriptor-sha256:{:x}", sha2::Sha256::digest(&bytes));
    let mark_len = mark.len();
    let mark = proc_macro2::Literal::byte_string(mark.as_bytes());
    let contracts = descriptor["contracts"]
        .as_object()
        .ok_or("descriptor.json lists no contracts")?;
    let mut read = vec![path];
    let mut modules = Vec::new();
    for (label, contract) in contracts {
        let module: syn::Ident = syn::parse_str(&label.replace('-', "_"))
            .map_err(|_| format!("[contracts.{label}] is not a Rust name; rename the label"))?;
        let address =
            contract["address"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(chain, address)| {
                    let address = address.as_str().unwrap_or_default();
                    quote!((#chain, #address))
                });
        // An address-only entry has no interface.
        let calls = match (contract["family"].as_str(), contract["interface"].as_str()) {
            (Some("evm"), Some(interface)) => {
                read.push(root.join(interface));
                evm(&root.join(interface), label, contract)?
            }
            _ => Tokens::new(),
        };
        modules.push(quote! {
            pub mod #module {
                /// Deployments by chain name.
                pub const ADDRESS: &[(&str, &str)] = &[#(#address),*];
                #calls
            }
        });
    }
    // The files read, so a change rebuilds the crate.
    let read = read.iter().map(|p| p.to_string_lossy().into_owned());
    Ok(quote! {
        #(const _: &[u8] = include_bytes!(#read);)*
        const _: () = {
            #[cfg_attr(target_family = "wasm", unsafe(link_section = "aomi-descriptor"))]
            #[used]
            static DESCRIPTOR: [u8; #mark_len] = *#mark;
        };
        #(#modules)*
    })
}

/// The ABI's functions that the descriptor lists, as `sol!` call types.
#[cfg(feature = "evm")]
fn evm(file: &Path, label: &str, contract: &Value) -> Result<Tokens, String> {
    use alloy_json_abi::JsonAbi;

    let abi: JsonAbi = serde_json::from_value(json(file)?).map_err(|e| e.to_string())?;
    let names = |key: &str, field: &str| -> Vec<String> {
        let items = contract[key].as_array().into_iter().flatten();
        items
            .filter_map(|item| match field {
                "" => item.as_str(),
                field => item[field].as_str(),
            })
            .map(str::to_owned)
            .collect()
    };
    let listed: Vec<String> = names("writes", "signature")
        .into_iter()
        .chain(names("reads", ""))
        .collect();
    let mut kept = JsonAbi::new();
    for function in abi.functions() {
        let signature = function.signature();
        if listed
            .iter()
            .any(|l| *l == signature || *l == function.name)
        {
            let overloads = kept.functions.entry(function.name.clone()).or_default();
            overloads.push(function.clone());
        }
    }
    let name: String = label
        .split('-')
        .flat_map(|word| {
            let mut chars = word.chars();
            let first = chars.next().map(|c| c.to_ascii_uppercase());
            first.into_iter().chain(chars)
        })
        .collect();
    let sol: Tokens = kept
        .to_sol(&name, None)
        .parse()
        .map_err(|e| format!("{}: {e}", file.display()))?;
    let interface = syn::Ident::new(&name, Span::call_site());
    Ok(quote! {
        ::aomi_sdk::alloy::sol_types::sol! {
            #![sol(alloy_sol_types = ::aomi_sdk::alloy::sol_types)]
            #sol
        }
        pub use #interface::*;
    })
}

#[cfg(not(feature = "evm"))]
fn evm(_: &Path, label: &str, _: &Value) -> Result<Tokens, String> {
    Err(format!(
        "[contracts.{label}] has an EVM interface; enable the aomi-sdk `evm` feature"
    ))
}

fn json(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}
