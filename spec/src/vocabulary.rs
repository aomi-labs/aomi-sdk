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

/// The native coins of [`CHAINS`], `(chain, symbol, name)`: what no
/// package's own token may read as on that chain, held by the release check
/// the host runs and `aomi-build-core check` alike (CONTRACT.md §17). A
/// chain whose fees are paid in a token, or not listed, reserves none.
pub const NATIVE_COINS: [(&str, &str, &str); 24] = [
    ("ethereum", "ETH", "Ether"),
    ("sepolia", "ETH", "Ether"),
    ("arbitrum", "ETH", "Ether"),
    ("optimism", "ETH", "Ether"),
    ("polygon", "POL", "Polygon Ecosystem Token"),
    ("polygon", "MATIC", "Polygon"),
    ("base", "ETH", "Ether"),
    ("megaeth", "ETH", "Ether"),
    ("robinhood", "ETH", "Ether"),
    ("robinhood-testnet", "ETH", "Ether"),
    ("monad", "MON", "Monad"),
    ("monad-testnet", "MON", "Monad"),
    ("arc", "USDC", "USD Coin"),
    ("arc-testnet", "USDC", "USD Coin"),
    ("unifi-testnet", "ETH", "Ether"),
    ("bsc", "BNB", "BNB"),
    ("gnosis", "XDAI", "xDAI"),
    ("unichain", "ETH", "Ether"),
    ("zksync-era", "ETH", "Ether"),
    ("worldchain", "ETH", "Ether"),
    ("hyperevm", "HYPE", "Hype"),
    ("avalanche", "AVAX", "Avalanche"),
    ("katana", "ETH", "Ether"),
    ("solana", "SOL", "Solana"),
];

/// An own token's `tags`: a dollar stablecoin, a policy (permissioned)
/// token, a wrapped native coin, a bridged copy of another chain's token.
pub const TOKEN_TAGS: [&str; 4] = ["usd-stable", "policy", "wrapped", "bridged"];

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

/// `evm:*` or `svm:*`: every chain of the family the host serves.
pub fn wildcard(family: Family) -> &'static str {
    match family {
        Family::Evm => "evm:*",
        Family::Svm => "svm:*",
    }
}

/// The family a wildcard covers, in either spelling: older manifests wrote
/// the bare family word.
pub(crate) fn wildcard_family(chain: &str) -> Option<Family> {
    [Family::Evm, Family::Svm]
        .into_iter()
        .find(|f| chain == wildcard(*f) || chain == word(*f))
}

/// The spelling a release stores: a wildcard as `evm:*` / `svm:*`.
pub fn canonical_chain(chain: &str) -> &str {
    match wildcard_family(chain) {
        Some(f) => wildcard(f),
        None => chain,
    }
}

/// How Library and Build display a chain selector.
pub fn chain_label(chain: &str) -> &str {
    match wildcard_family(chain) {
        Some(Family::Evm) => "All EVM chains",
        Some(Family::Svm) => "All Solana chains",
        None => chain,
    }
}

/// The family of a wildcard or one of [`CHAINS`].
pub fn family(chain: &str) -> Option<Family> {
    wildcard_family(chain).or_else(|| {
        CHAINS
            .iter()
            .find(|(name, ..)| *name == chain)
            .map(|(_, family, _)| *family)
    })
}

/// `evm` or `svm`.
pub fn word(family: Family) -> &'static str {
    match family {
        Family::Evm => "evm",
        Family::Svm => "svm",
    }
}

/// An agent's chain scope from its packages' chains: known selectors only,
/// sorted, without repeats, a wildcard absorbing the names of its family.
#[cfg(feature = "release")]
pub(crate) fn chain_scope(chains: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<String> {
    let chains: std::collections::BTreeSet<String> = (chains.into_iter())
        .map(|chain| canonical_chain(chain.as_ref()).to_owned())
        .collect();
    let absorbed = |chain: &str| {
        wildcard_family(chain).is_none()
            && family(chain).is_some_and(|f| chains.contains(wildcard(f)))
    };
    chains
        .iter()
        .filter(|chain| family(chain).is_some() && !absorbed(chain))
        .cloned()
        .collect()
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

    /// RV-SDK4 C4: every chain names its native coin, but the chains
    /// whose fees are paid in a token.
    #[test]
    fn every_chain_with_a_native_coin_reserves_it() {
        const FEE_TOKEN: [&str; 2] = ["stable", "tempo"];
        for (name, ..) in CHAINS {
            let listed = NATIVE_COINS.iter().any(|(chain, ..)| *chain == name);
            assert_eq!(listed, !FEE_TOKEN.contains(&name), "{name}");
        }
        assert!(NATIVE_COINS.contains(&("unifi-testnet", "ETH", "Ether")));
    }

    #[cfg(feature = "release")]
    #[test]
    fn a_wildcard_absorbs_the_names_of_its_family() {
        assert_eq!(
            chain_scope(["solana", "base", "evm", "evm:*", "unknown"]),
            ["evm:*", "solana"]
        );
        assert_eq!(chain_scope(["solana", "svm", "base"]), ["base", "svm:*"]);
    }
}
