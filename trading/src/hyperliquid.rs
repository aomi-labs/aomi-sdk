//! Hyperliquid signs L1 actions in MessagePack field order. Always hash
//! typed structs, including after loading an intent from JSONB.
use crate::{Intent, Message, Network, Result, Review, Role, address};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha3::{Digest, Keccak256};

pub const ZERO: &str = "0x0000000000000000000000000000000000000000";
pub const AGENT_NAME: &str = "Aomi";
pub const TTL_MS: u64 = 120_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub nonce: u64,
    pub operation: Operation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Approve { agent: String, until: u64 },
    Revoke,
    ClassTransfer { amount: String, to_perp: bool },
    Withdraw { amount: String },
    Trade { action: Trade },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Trade {
    Order {
        orders: Vec<Order>,
        grouping: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        builder: Option<Builder>,
    },
    Cancel {
        cancels: Vec<Cancel>,
    },
    #[serde(rename_all = "camelCase")]
    UpdateLeverage {
        asset: u32,
        is_cross: bool,
        leverage: u32,
    },
    #[serde(rename_all = "camelCase")]
    UpdateIsolatedMargin {
        asset: u32,
        is_buy: bool,
        ntli: i64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Builder {
    pub b: String,
    pub f: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    pub a: u32,
    pub b: bool,
    pub p: String,
    pub s: String,
    pub r: bool,
    pub t: OrderType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub c: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum OrderType {
    Limit {
        tif: Tif,
    },
    #[serde(rename_all = "camelCase")]
    Trigger {
        is_market: bool,
        trigger_px: String,
        tpsl: Trigger,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tif {
    Ioc,
    Gtc,
    Alo,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trigger {
    Tp,
    Sl,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cancel {
    pub a: u32,
    pub o: u64,
}

/// Positive canonical wire decimal, no exponents or ambiguous rounding.
pub fn decimal(s: &str, places: usize) -> bool {
    let (a, b) = s.split_once('.').unwrap_or((s, ""));
    !a.is_empty()
        && a.len() <= 18
        && (a == "0" || !a.starts_with('0'))
        && b.len() <= places
        && !s.ends_with('.')
        && !b.ends_with('0')
        && s != "0"
        && a.bytes().chain(b.bytes()).all(|v| v.is_ascii_digit())
}

impl Trade {
    pub fn connection_id(&self, nonce: u64, expiry: Option<u64>) -> Result<String> {
        let data = rmp_serde::to_vec_named(self).map_err(|_| "invalid exchange action")?;
        // The native owner account has no vault address. Both absence of
        // a vault and presence of an expiry have a zero marker on the wire.
        let mut hash = Keccak256::new();
        hash.update(data);
        hash.update(nonce.to_be_bytes());
        hash.update([0]);
        if let Some(deadline) = expiry {
            hash.update([0]);
            hash.update(deadline.to_be_bytes());
        }
        Ok(format!("0x{}", hex::encode(hash.finalize())))
    }

    pub fn asset(&self) -> Result<u32> {
        match self {
            Self::Order { orders, .. } if orders.len() == 1 => Ok(orders[0].a),
            Self::Cancel { cancels } if cancels.len() == 1 => Ok(cancels[0].a),
            Self::UpdateLeverage { asset, .. } | Self::UpdateIsolatedMargin { asset, .. } => {
                Ok(*asset)
            }
            _ => Err("expected one bounded trading action"),
        }
    }

    pub fn reduces_risk(&self) -> bool {
        matches!(self, Self::Cancel { .. })
            || matches!(self, Self::UpdateIsolatedMargin {ntli,..} if *ntli>0)
            || matches!(self, Self::Order{orders,..} if orders.len()==1 && orders[0].r)
    }

    fn describe(&self) -> Result<String> {
        let asset = self.asset()?;
        if asset >= 10_000 {
            return Err("only native perpetual markets are supported");
        }
        Ok(match self {
            Self::Order {
                orders,
                grouping,
                builder,
            } => {
                if grouping != "na" || builder.is_some() {
                    return Err("order grouping or builder fees are disabled");
                }
                let order = &orders[0];
                if !decimal(&order.s, 6)
                    || !decimal(&order.p, 6)
                    || order.c.as_deref().is_none_or(|id| {
                        id.len() != 34
                            || !id.starts_with("0x")
                            || !id[2..].bytes().all(|c| c.is_ascii_hexdigit())
                    })
                {
                    return Err("invalid size, limit price or client id");
                }
                let kind = match &order.t {
                    OrderType::Limit { tif } => match tif {
                        Tif::Ioc => "immediate or cancel",
                        Tif::Gtc => "good until cancelled",
                        Tif::Alo => "post only",
                    }
                    .to_owned(),
                    OrderType::Trigger {
                        is_market,
                        trigger_px,
                        tpsl,
                    } => {
                        if !order.r || !decimal(trigger_px, 6) || *is_market {
                            return Err("only reduce-only trigger limits are supported");
                        }
                        let leg = match tpsl {
                            Trigger::Sl => "stop loss",
                            Trigger::Tp => "take profit",
                        };
                        format!("{leg} at {trigger_px}")
                    }
                };
                let side = if order.b { "Buy" } else { "Sell" };
                let reduce = if order.r { " reduce-only" } else { "" };
                format!(
                    "{side} {} on market {asset} at limit {} USD ({kind}{reduce})",
                    order.s, order.p
                )
            }
            Self::Cancel { cancels } => {
                if cancels[0].o == 0 {
                    return Err("missing order id");
                }
                format!("Cancel order {} on market {asset}", cancels[0].o)
            }
            Self::UpdateLeverage {
                is_cross, leverage, ..
            } => {
                if *leverage == 0 {
                    return Err("leverage must be positive");
                }
                let mode = if *is_cross { "cross" } else { "isolated" };
                format!("Set market {asset} to {leverage}× {mode} margin")
            }
            Self::UpdateIsolatedMargin { is_buy, ntli, .. } => {
                if !is_buy || *ntli == 0 {
                    return Err("invalid isolated margin change");
                }
                let value = ntli.unsigned_abs();
                let direction = if *ntli > 0 { "Add" } else { "Remove" };
                format!(
                    "{direction} {}.{:06} USDC isolated margin on market {asset}",
                    value / 1_000_000,
                    value % 1_000_000
                )
            }
        })
    }
}

fn typed(domain: &str, chain: u64, name: &str, schema: &[(&str, &str)], message: Value) -> Message {
    let fields = schema
        .iter()
        .map(|(key, ty)| json!({"name":key,"type":ty}))
        .collect::<Vec<_>>();
    Message::Typed(json!({
        "domain":{"name":domain,"chainId":chain,"version":"1","verifyingContract":ZERO},
        "types":{
            "EIP712Domain":[{"name":"name","type":"string"},{"name":"version","type":"string"},{"name":"chainId","type":"uint256"},{"name":"verifyingContract","type":"address"}],
            (name):fields
        },
        "primaryType":name,"message":message
    }))
}

impl Request {
    pub fn funding(&self) -> bool {
        matches!(
            self.operation,
            Operation::ClassTransfer { .. } | Operation::Withdraw { .. }
        )
    }

    fn owner(&self, intent: &Intent) -> Result<(Message, String, &'static str)> {
        let chain = match intent.network {
            Network::Mainnet => "Mainnet",
            Network::Testnet => "Testnet",
        };
        let build = |name: &str, fields: &[(&str, &str)], payload: Value| {
            let mut types = vec![("hyperliquidChain", "string")];
            types.extend_from_slice(fields);
            typed(
                "HyperliquidSignTransaction",
                42161,
                &format!("HyperliquidTransaction:{name}"),
                &types,
                payload,
            )
        };
        let nonce = self.nonce;
        Ok(match &self.operation {
            Operation::Approve { .. } | Operation::Revoke => {
                let (agent, name, desc) = match &self.operation {
                    Operation::Approve { agent, until } => {
                        if !address(agent)
                            || agent.eq_ignore_ascii_case(&intent.owner)
                            || *until <= nonce
                            || *until > nonce.saturating_add(180 * 86_400_000)
                        {
                            return Err("invalid trading key or expiry");
                        }
                        (
                            agent.as_str(),
                            format!("{AGENT_NAME} valid_until {until}"),
                            format!(
                                "Allow Aomi key {agent} to trade until {}. Trading can lose margin",
                                crate::utc(*until / 1000)?
                            ),
                        )
                    }
                    _ => (
                        ZERO,
                        AGENT_NAME.to_owned(),
                        "Revoke Aomi trading key. Open orders remain active".into(),
                    ),
                };
                (
                    build(
                        "ApproveAgent",
                        &[
                            ("agentAddress", "address"),
                            ("agentName", "string"),
                            ("nonce", "uint64"),
                        ],
                        json!({"hyperliquidChain":chain,"agentAddress":agent,"agentName":name,"nonce":nonce}),
                    ),
                    desc,
                    "approveAgent",
                )
            }
            Operation::ClassTransfer { amount, to_perp } => {
                if !decimal(amount, 6) {
                    return Err("invalid transfer amount");
                }
                let direction = if *to_perp {
                    "spot to perps"
                } else {
                    "perps to spot"
                };
                (
                    build(
                        "UsdClassTransfer",
                        &[
                            ("amount", "string"),
                            ("toPerp", "bool"),
                            ("nonce", "uint64"),
                        ],
                        json!({"hyperliquidChain":chain,"amount":amount,"toPerp":to_perp,"nonce":nonce}),
                    ),
                    format!("Move {amount} USDC from {direction}"),
                    "usdClassTransfer",
                )
            }
            Operation::Withdraw { amount } => {
                // The destination is signed as a string, unlike an address in EIP-712.
                if intent.owner.bytes().any(|b| b.is_ascii_uppercase()) {
                    return Err("withdrawal owner must be lowercase");
                }
                if !decimal(amount, 6) {
                    return Err("invalid withdrawal amount");
                }
                let destination = match intent.network {
                    Network::Mainnet => "Arbitrum",
                    Network::Testnet => "Arbitrum Sepolia",
                };
                (
                    build(
                        "Withdraw",
                        &[
                            ("destination", "string"),
                            ("amount", "string"),
                            ("time", "uint64"),
                        ],
                        json!({"hyperliquidChain":chain,"destination":intent.owner,"amount":amount,"time":nonce}),
                    ),
                    format!(
                        "Withdraw {amount} USDC to the owner on {destination} · estimated fee 1 USDC"
                    ),
                    "withdraw3",
                )
            }
            Operation::Trade { .. } => return Err("expected owner operation"),
        })
    }

    pub fn review(&self, intent: &Intent, now: u64) -> Result<Review> {
        let expires_at_ms = self.nonce.checked_add(TTL_MS).ok_or("invalid nonce")?;
        if self.nonce > now.saturating_add(10_000) || (self.funding() && intent.binding.is_some()) {
            return Err("invalid nonce or funding signer");
        }
        let (message, description, role) = match &self.operation {
            Operation::Trade { action } => {
                let description = action.describe()?;
                let source = match intent.network {
                    Network::Mainnet => "a",
                    Network::Testnet => "b",
                };
                let hash = action.connection_id(self.nonce, Some(expires_at_ms))?;
                let message = typed(
                    "Exchange",
                    1337,
                    "Agent",
                    &[("source", "string"), ("connectionId", "bytes32")],
                    json!({"source":source,"connectionId":hash}),
                );
                (message, description, Role::Trading)
            }
            _ => {
                let (message, description, _) = self.owner(intent)?;
                (message, description, Role::Owner)
            }
        };
        Ok(Review {
            message,
            description,
            role,
            expires_at_ms,
        })
    }

    /// The exact unsigned request body for /exchange.
    pub fn envelope(&self, intent: &Intent) -> Result<Value> {
        let nonce = self.nonce;
        if let Operation::Trade { action } = &self.operation {
            return Ok(
                json!({"action":action,"nonce":nonce,"expiresAfter":nonce.checked_add(TTL_MS).ok_or("invalid nonce")?}),
            );
        }
        let (Message::Typed(typed), _, kind) = self.owner(intent)? else {
            return Err("expected typed data");
        };
        let mut action = typed["message"].clone();
        action["type"] = json!(kind);
        action["signatureChainId"] = json!("0xa4b1");
        Ok(json!({"action":action,"nonce":nonce}))
    }
}
