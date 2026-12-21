//! Lighter Core ECDSA transactions. Wire order and fixtures follow
//! elliottech/lighter-go v1.0.16, types/txtypes. ECgFp5 keys are unsupported.
use crate::{Message, Network, Result, Review, Role};
use poseidon_hash::{Goldilocks, hash_to_quintic_extension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX48: u64 = (1 << 48) - 1;
// Lighter reserves the all-ones account index and market 255.
const NIL_MARKET: u32 = 255;
// The venue's revoke sentinel is not a public key. Only the dedicated
// Revoke action may encode it.
const REVOKE: [u8; 33] = {
    let mut bytes = [0; 33];
    bytes[0] = 2;
    bytes
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub account: u64,
    pub slot: u8,
    pub operation: Operation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Restrict {
        key: String,
        markets: Vec<u32>,
        until: u64,
        timestamp: u64,
    },
    Transaction {
        nonce: u64,
        expires_at: u64,
        tx: Transaction,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Transaction {
    Register {
        key: String,
    },
    Revoke,
    Order {
        market: u32,
        client_id: u64,
        amount: u64,
        price: u32,
        sell: bool,
        reduce_only: bool,
        market_order: bool,
        expiry: u64,
    },
    Cancel {
        market: u32,
        index: u64,
    },
}

impl Transaction {
    pub fn code(&self) -> u8 {
        match self {
            Self::Register { .. } | Self::Revoke => 54,
            Self::Order { .. } => 14,
            Self::Cancel { .. } => 15,
        }
    }

    pub fn market(&self) -> Option<u32> {
        match self {
            Self::Order { market, .. } | Self::Cancel { market, .. } => Some(*market),
            _ => None,
        }
    }
}

fn public_key(text: &str) -> Result<[u8; 33]> {
    let mut bytes = [0; 33];
    hex::decode_to_slice(text, &mut bytes).map_err(|_| "expected a compressed ECDSA public key")?;
    if hex::encode(bytes) != text || k256::PublicKey::from_sec1_bytes(&bytes).is_err() {
        return Err("invalid compressed ECDSA public key");
    }
    Ok(bytes)
}

fn hash(fields: &[u64], attributes: &[(u64, u64)]) -> [u8; 40] {
    let h = hash_to_quintic_extension(&fields.iter().copied().map(Goldilocks).collect::<Vec<_>>());
    if attributes.is_empty() {
        return h.to_bytes_le();
    }
    let mut values = [Goldilocks(0); 8];
    for (pair, &(kind, value)) in values.as_chunks_mut::<2>().0.iter_mut().zip(attributes) {
        pair.copy_from_slice(&[Goldilocks(kind), Goldilocks(value)]);
    }
    let a = hash_to_quintic_extension(&values);
    hash_to_quintic_extension(&[h.0, a.0].concat()).to_bytes_le()
}

impl Request {
    pub fn tx_hash(&self, network: Network) -> Result<[u8; 40]> {
        let Operation::Transaction { tx, .. } = &self.operation else {
            return Err("restrictions are signed by the owner");
        };
        Ok(hash(
            &self.fields(network)?,
            if matches!(tx, Transaction::Revoke) {
                &[(9, 1)]
            } else {
                &[]
            },
        ))
    }

    fn validate_key_slot(&self) -> Result<()> {
        if self.account >= MAX48 || !(4..=254).contains(&self.slot) {
            return Err("invalid Lighter account or reserved slot");
        }
        Ok(())
    }

    fn fields(&self, network: Network) -> Result<Vec<u64>> {
        let Operation::Transaction {
            nonce,
            expires_at,
            tx,
        } = &self.operation
        else {
            return Err("not a transaction");
        };
        self.validate_key_slot()?;
        if tx.market() == Some(NIL_MARKET) {
            return Err("reserved Lighter market");
        }
        if *nonce > i64::MAX as u64 || *expires_at > MAX48 {
            return Err("invalid nonce or expiry");
        }
        let mut fields = vec![
            network.lighter_chain(),
            tx.code() as u64,
            *nonce,
            *expires_at,
            self.account,
            self.slot as u64,
        ];
        match tx {
            Transaction::Register { .. } | Transaction::Revoke => {
                let bytes = if let Transaction::Register { key } = tx {
                    public_key(key)?
                } else {
                    REVOKE
                };
                for limb in bytes[1..].rchunks_exact(4) {
                    fields.push(u32::from_be_bytes(limb.try_into().unwrap()) as u64);
                }
                fields.push((bytes[0] & 1) as u64);
            }
            Transaction::Order {
                market,
                client_id,
                amount,
                price,
                sell,
                reduce_only,
                market_order,
                expiry,
            } => {
                if !(1..=MAX48).contains(client_id)
                    || !(1..=MAX48).contains(amount)
                    || *price == 0
                    || (*market_order != (*expiry == 0))
                    || *expiry > MAX48
                {
                    return Err("invalid order units, time in force or client id");
                }
                fields.extend([
                    u64::from(*market),
                    *client_id,
                    *amount,
                    u64::from(*price),
                    u64::from(*sell),
                    u64::from(*market_order),
                    u64::from(!market_order),
                    u64::from(*reduce_only),
                    0,
                    *expiry,
                ]);
            }
            Transaction::Cancel { market, index } => {
                if *index == 0 || *index >= (1 << 60) {
                    return Err("invalid cancel index");
                }
                fields.extend([u64::from(*market), *index]);
            }
        }
        Ok(fields)
    }

    /// JSON for sendTx. The submitting host adds Sig and the owner's L1Sig
    /// on registration. All numeric fields come from the hash input.
    pub fn tx_info(&self, network: Network) -> Result<Value> {
        let fields = self.fields(network)?;
        let mut out = json!({"AccountIndex":self.account,"ApiKeyIndex":self.slot,"Nonce":fields[2],"ExpiredAt":fields[3]});
        let Operation::Transaction { tx, .. } = &self.operation else {
            return Err("not a transaction");
        };
        match tx {
            Transaction::Register { key } => out["PubKey"] = json!(public_key(key)?.as_slice()),
            Transaction::Revoke => {
                out["PubKey"] = json!(REVOKE.as_slice());
                out["L2TxAttributes"] = json!({"9":1});
                out["L1Sig"] = json!("");
            }
            Transaction::Order { .. } => {
                for (name, value) in [
                    "MarketIndex",
                    "ClientOrderIndex",
                    "BaseAmount",
                    "Price",
                    "IsAsk",
                    "Type",
                    "TimeInForce",
                    "ReduceOnly",
                    "TriggerPrice",
                    "OrderExpiry",
                ]
                .into_iter()
                .zip(&fields[6..])
                {
                    out[name] = json!(value);
                }
            }
            Transaction::Cancel { .. } => {
                out["MarketIndex"] = json!(fields[6]);
                out["Index"] = json!(fields[7]);
            }
        }
        Ok(out)
    }

    pub fn review(&self, network: Network, now: u64) -> Result<Review> {
        let Self {
            account,
            slot,
            operation,
        } = self;
        let chain = network.lighter_chain();
        let (role, description, body, expires_at_ms) = match operation {
            Operation::Restrict {
                key,
                markets,
                until,
                timestamp,
            } => {
                self.validate_key_slot()?;
                public_key(key)?;
                if markets.contains(&NIL_MARKET)
                    || markets.is_empty()
                    || markets.len() > 16
                    || !markets.windows(2).all(|p| p[0] < p[1])
                    || *until <= now / 1000
                    || *until > now / 1000 + 180 * 86400
                    || timestamp.abs_diff(now / 1000) > 120
                {
                    return Err("invalid trading key restrictions");
                }
                let markets = json!(markets);
                let body = format!(
                    "Set API Key Restrictions\n\naccount index: {account:#018x}\napi key index: {slot:#018x}\npubkey: 0x{key}\nmarket ids: {markets}\nseries: []\nallowed ips: []\nvalid until: {until:#018x}\ntimestamp: {timestamp:#018x}\nchainId: {chain:#018x}\nOnly sign this message for a trusted client!"
                );
                (
                    Role::Owner,
                    format!(
                        "Limit key {slot} to markets {markets} until {}",
                        crate::utc(*until)?
                    ),
                    body,
                    timestamp.saturating_add(120).saturating_mul(1000),
                )
            }
            Operation::Transaction {
                nonce,
                expires_at,
                tx,
            } => {
                let hash = self.tx_hash(network)?;
                let body = format!("0x{}", hex::encode(hash));
                let (role, desc, body) = match tx {
                    Transaction::Register { key } => {
                        let body = format!(
                            "Register Lighter Account\n\npubkey: 0x{key}\nnonce: {nonce:#018x}\naccount index: {account:#018x}\napi key index: {slot:#018x}\nexpired at: {expires_at:#018x}\nchainId: {chain:#018x}"
                        );
                        (
                            Role::Owner,
                            format!("Register trading key {slot} ({key})"),
                            body,
                        )
                    }
                    Transaction::Revoke => (
                        Role::Trading,
                        format!("Revoke key {slot}. Open orders remain active"),
                        body,
                    ),
                    Transaction::Order {
                        market,
                        amount,
                        price,
                        sell,
                        reduce_only,
                        market_order,
                        expiry,
                        ..
                    } => {
                        if !market_order && *expiry <= now {
                            return Err("limit order expired");
                        }
                        let side = if *sell { "Sell" } else { "Buy" };
                        let reduce = if *reduce_only { " reduce-only" } else { "" };
                        let tif = if *market_order {
                            "IOC".into()
                        } else {
                            format!("GTT until {}", crate::utc(*expiry / 1000)?)
                        };
                        (
                            Role::Trading,
                            format!(
                                "{side} {amount} base lots on market {market} at {price} ticks, {tif}{reduce}"
                            ),
                            body,
                        )
                    }
                    Transaction::Cancel { market, index } => (
                        Role::Trading,
                        format!("Cancel order {index} on market {market}"),
                        body,
                    ),
                };
                (role, desc, body, *expires_at)
            }
        };
        Ok(Review {
            role,
            description: format!("{description} · account {account}"),
            message: Message::Personal(body),
            expires_at_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Independent vectors from elliottech/lighter-go v1.0.16, GetL1SignatureBody and Hash(300).
    fn request(nonce: u64, tx: Transaction) -> Request {
        Request {
            account: 1683,
            slot: 17,
            operation: Operation::Transaction {
                nonce,
                expires_at: 1800000000000,
                tx,
            },
        }
    }

    #[test]
    fn official_ecdsa_vectors() {
        let network = Network::Testnet;
        let reg = request(
            1,
            Transaction::Register {
                key: "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798".into(),
            },
        );
        let order = request(
            2,
            Transaction::Order {
                market: 0,
                client_id: 123456,
                amount: 100,
                price: 100000,
                sell: false,
                reduce_only: false,
                market_order: false,
                expiry: 1800002000000,
            },
        );
        let cancel = request(
            3,
            Transaction::Cancel {
                market: 0,
                index: 123456,
            },
        );
        let revoke = request(4, Transaction::Revoke);
        let review = reg.review(network, 1799999990000).unwrap();
        assert_eq!(review.message, Message::Personal("Register Lighter Account\n\npubkey: 0x0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798\nnonce: 0x0000000000000001\naccount index: 0x0000000000000693\napi key index: 0x0000000000000011\nexpired at: 0x000001a3185c5000\nchainId: 0x000000000000012c".into()));
        for (request, expected) in [
            (
                &reg,
                "282be012100fff53d4d41b8016de7e4f8b892f67050c0a7a9877d6fcecb8c361341545c89f617c32",
            ),
            (
                &order,
                "23316af2565e6f5ab22cbc5d8b8ea35f7160aa88ce9c1ea9eac5a11a988ff8bd25640194878f2f4c",
            ),
            (
                &cancel,
                "9b03b0e0a38d57e10dc42cfce2979fd3d6efe37edcc5858547df6771225769680e625495d904968d",
            ),
            (
                &revoke,
                "0a69126d6f63494b14363e8ba960db078120dc9e85189514c1e8e89c1de43839879012629117ca9d",
            ),
        ] {
            assert_eq!(hex::encode(request.tx_hash(network).unwrap()), expected);
            assert_ne!(
                request.tx_hash(Network::Mainnet).unwrap(),
                request.tx_hash(network).unwrap()
            );
        }
        let attrs = hash(
            &order.fields(network).unwrap(),
            &[(1, 99), (2, 100), (3, 20)],
        );
        assert_eq!(
            hex::encode(attrs),
            "716f346a855436cf47f2dd0e35df40afa4f566a6b868915a21a3583eb73d000ee1507a35a2fb6291"
        );
        assert_eq!(
            revoke.tx_info(network).unwrap()["L2TxAttributes"],
            json!({"9":1})
        );
        assert_eq!(order.tx_info(network).unwrap()["ClientOrderIndex"], 123456);
    }
    #[test]
    fn reserved_identifiers_cannot_reach_review_hash_or_wire() {
        let net = Network::Testnet;
        let cancel = |market| Transaction::Cancel { market, index: 1 };
        let mut valid = request(1, cancel(0));
        valid.account = MAX48 - 1;
        assert!(valid.review(net, 1799999990000).is_ok());
        valid.account = MAX48;
        let order = Transaction::Order {
            market: 255,
            client_id: 1,
            amount: 10,
            price: 2500,
            sell: true,
            reduce_only: true,
            market_order: true,
            expiry: 0,
        };
        for req in [valid, request(2, cancel(255)), request(3, order)] {
            assert!(req.review(net, 1799999990000).is_err());
            assert!(req.tx_hash(net).is_err());
            assert!(req.tx_info(net).is_err());
        }
    }

    #[test]
    fn registration_and_restriction_require_an_actual_public_key() {
        let net = Network::Testnet;
        for key in [hex::encode(REVOKE), format!("02{}", "ff".repeat(32))] {
            let register = request(1, Transaction::Register { key: key.clone() });
            assert!(register.review(net, 1799999990000).is_err());
            assert!(register.tx_info(net).is_err());
            assert!(register.tx_hash(net).is_err());
            let restrict = Request {
                account: 1,
                slot: 4,
                operation: Operation::Restrict {
                    key,
                    markets: vec![0],
                    until: 2000,
                    timestamp: 1000,
                },
            };
            assert!(restrict.review(net, 1_000_000).is_err());
        }
        let revoke = request(1, Transaction::Revoke);
        assert_eq!(
            revoke.tx_info(net).unwrap()["PubKey"],
            json!(REVOKE.as_slice())
        );
    }

    #[test]
    fn no_reserved_keys_or_unrestricted_access() {
        let mut req = Request {
            account: 1,
            slot: 3,
            operation: Operation::Restrict {
                key: "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798".into(),
                markets: vec![0],
                until: 2000,
                timestamp: 1000,
            },
        };
        assert!(req.review(Network::Testnet, 1_000_000).is_err());
        req.slot = 4;
        let review = req.review(Network::Testnet, 1_000_000).unwrap();
        assert!(review.description.contains("01 Jan 1970 00:33:20 UTC"));
        req.account = MAX48;
        assert!(req.review(Network::Testnet, 1_000_000).is_err());
        req.account = 1;
        if let Operation::Restrict { markets, .. } = &mut req.operation {
            markets.push(NIL_MARKET);
        }
        assert!(req.review(Network::Testnet, 1_000_000).is_err());
        if let Operation::Restrict { markets, .. } = &mut req.operation {
            markets.clear()
        }
        assert!(req.review(Network::Testnet, 1_000_000).is_err());
    }
}
