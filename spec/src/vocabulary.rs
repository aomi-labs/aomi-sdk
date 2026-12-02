//! The words an `aomi.toml` may use for chains and tags. Publish refuses any
//! other word; adding one is a one-line change here.

use aomi_sandbox::Family;

/// The chains a package or agent may name: name, family and EVM chain id.
/// `chains` hold these names and the wildcards `evm:*` and `svm:*`; each
/// backend expands the wildcards to the chains it has providers for. A
/// name this backend does not serve is valid; it drops out at turn start.
pub const CHAINS: [(&str, Family, Option<u64>); 25] = [
    ("ethereum", Family::Evm, Some(1)),
    ("sepolia", Family::Evm, Some(11155111)),
    ("arbitrum", Family::Evm, Some(42161)),
    ("optimism", Family::Evm, Some(10)),
    ("polygon", Family::Evm, Some(137)),
    ("base", Family::Evm, Some(8453)),
    ("megaeth", Family::Evm, Some(4326)),
    ("robinhood", Family::Evm, Some(4663)),
    ("robinhood-testnet", Family::Evm, Some(46630)),
    ("monad", Family::Evm, Some(143)),
    ("monad-testnet", Family::Evm, Some(10143)),
    ("arc", Family::Evm, Some(5042)),
    ("arc-testnet", Family::Evm, Some(5042002)),
    ("unifi-testnet", Family::Evm, Some(2092151908)),
    ("bsc", Family::Evm, Some(56)),
    ("gnosis", Family::Evm, Some(100)),
    ("unichain", Family::Evm, Some(130)),
    ("zksync-era", Family::Evm, Some(324)),
    ("worldchain", Family::Evm, Some(480)),
    ("stable", Family::Evm, Some(988)),
    ("hyperevm", Family::Evm, Some(999)),
    ("tempo", Family::Evm, Some(4217)),
    ("avalanche", Family::Evm, Some(43114)),
    ("katana", Family::Evm, Some(747474)),
    ("solana", Family::Svm, None),
];

/// `[package] tags`: what a package is for, used by selectors and the
/// Library filter.
pub const TAGS: [&str; 13] = [
    "lending",
    "dex",
    "bridge",
    "staking",
    "perps",
    "prediction",
    "payments",
    "yield",
    "rwa",
    "nft",
    "data",
    "social",
    "wallet",
];

/// The spelling stored in a new release. Older manifests used the bare family.
pub fn canonical_chain(chain: &str) -> &str {
    match chain {
        "evm" => "evm:*",
        "svm" => "svm:*",
        other => other,
    }
}

/// How Library and Build display a chain selector.
pub fn chain_label(chain: &str) -> &str {
    match canonical_chain(chain) {
        "evm:*" => "All EVM chains",
        "svm:*" => "All Solana chains",
        name => name,
    }
}

pub fn wildcard(family: Family) -> &'static str {
    match family {
        Family::Evm => "evm:*",
        Family::Svm => "svm:*",
    }
}

/// The family of a wildcard or one of [`CHAINS`].
pub fn family(word: &str) -> Option<Family> {
    match canonical_chain(word) {
        "evm:*" => Some(Family::Evm),
        "svm:*" => Some(Family::Svm),
        _ => CHAINS
            .iter()
            .find(|(name, ..)| *name == word)
            .map(|(_, family, _)| *family),
    }
}

/// `evm` or `svm`.
pub fn word(family: Family) -> &'static str {
    match family {
        Family::Evm => "evm",
        Family::Svm => "svm",
    }
}

/// Read chain selectors from TOML or stored JSON, including the old wildcard spellings.
#[cfg(feature = "release")]
pub(crate) fn read_chains<'de, D>(de: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::{Deserialize, de::Error};
    let mut chains = Vec::new();
    for entry in Vec::<String>::deserialize(de)? {
        let chain = canonical_chain(&entry);
        if family(chain).is_none() {
            return Err(D::Error::custom(format!(
                "chain {chain:?} is not a known chain"
            )));
        }
        if chains.iter().any(|seen| seen == chain) {
            return Err(D::Error::custom(format!("chain {chain} is listed twice")));
        }
        chains.push(chain.to_owned());
    }
    Ok(Some(chains))
}

/// The editor suggests only the current spellings.
#[cfg(feature = "release")]
pub(crate) fn chains_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let names: Vec<_> = CHAINS
        .iter()
        .map(|(name, ..)| *name)
        .chain([wildcard(Family::Evm), wildcard(Family::Svm)])
        .collect();
    schemars::json_schema!({
        "type": "array", "items": { "type": "string", "enum": names },
        "minItems": 1, "uniqueItems": true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_cover_the_vocabulary_and_old_wildcards() {
        for (name, f, _) in CHAINS {
            assert_eq!(family(name), Some(f));
            assert_eq!(chain_label(name), name);
        }
        for (chain, label) in [
            ("evm", "All EVM chains"),
            ("evm:*", "All EVM chains"),
            ("svm", "All Solana chains"),
            ("svm:*", "All Solana chains"),
        ] {
            assert_eq!(chain_label(chain), label);
        }
    }
}
