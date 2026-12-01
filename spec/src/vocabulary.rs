//! The words an `aomi.toml` may use for chains and tags. Publish refuses any
//! other word; adding one is a one-line change here.

use aomi_sandbox::Family;

/// The chains a package or agent may name: name, family and EVM chain id.
/// `chains` hold these names and the family words `evm` and `svm`; each
/// backend expands the family words to the chains it has providers for. A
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

/// The family a chain word names: `evm`, `svm` or one of [`CHAINS`].
pub fn family(word: &str) -> Option<Family> {
    match word {
        "evm" => Some(Family::Evm),
        "svm" => Some(Family::Svm),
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
