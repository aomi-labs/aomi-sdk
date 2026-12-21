//! Portfolio identity shared by readers, account tools and verified receipts.
//! The chain is the reader's discovery anchor. The venue network and account
//! are separate, so mainnet and testnet balances never share a position.
use super::Network;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Venue {
    Hyperliquid,
    Lighter { account: u64 },
}

impl Venue {
    pub const fn chain(self) -> u64 {
        match self {
            Self::Hyperliquid => 42161,
            Self::Lighter { .. } => 1,
        }
    }

    pub fn namespace(self, network: Network) -> String {
        let (venue, account) = match self {
            Self::Hyperliquid => ("hyperliquid", 0),
            Self::Lighter { account } => ("lighter", account),
        };
        format!("venue:{venue}:{}:{account}", network.name())
    }

    pub fn key(self, network: Network, owner: &str, id: &str) -> String {
        format!(
            "eip155:{}/{}/{id}/{}",
            self.chain(),
            self.namespace(network),
            owner.to_ascii_lowercase()
        )
    }
}

pub fn position_id(market: u32, short: bool, symbol: &str) -> String {
    let side = if short { "short" } else { "long" };
    format!("{market}:{side}:{symbol}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_ticker_on_another_network_or_account_is_distinct() {
        let id = position_id(1, false, "ETH");
        let account = Venue::Lighter { account: 42 };
        let key = account.key(Network::Testnet, "0xAbC", &id);
        assert_eq!(key, "eip155:1/venue:lighter:testnet:42/1:long:ETH/0xabc");
        assert_ne!(key, account.key(Network::Mainnet, "0xabc", &id));
        assert_ne!(
            key,
            Venue::Lighter { account: 43 }.key(Network::Testnet, "0xabc", &id)
        );
        assert_ne!(key, Venue::Hyperliquid.key(Network::Testnet, "0xabc", &id));
        assert_ne!(id, position_id(1, true, "ETH"));
    }
}
