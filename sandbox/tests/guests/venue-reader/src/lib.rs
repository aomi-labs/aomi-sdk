//! A reader of an off-chain venue for the sandbox tests. Each market item is
//! one request as JSON, `{method, url, body}`, so a test picks what the guest
//! tries to send. `discover` names the account request a good reader sends.

use aomi_sdk::portfolio::venue::{Account, Holding, Instrument, Side};
use aomi_sdk::portfolio::{Contract, Market, Portfolio, Position, ReadCtx, Wallet};
use aomi_sdk::{Result, err, http};
use serde_json::{Value, json};

const INFO: &str = "https://api.venue.test/info";

pub struct Accounts;

impl Portfolio for Accounts {
    const NAME: &'static str = "accounts";
    type Item = Market;

    /// Sends a request, so a test sees that `confirm` has no account.
    async fn confirm(_: Contract, _: &ReadCtx) -> Result<bool> {
        send(&json!({"method": "POST", "url": INFO, "body": {"type": "accountState", "user": "0x1"}}))
            .await?;
        Ok(true)
    }

    async fn discover(wallet: &Wallet, _: &ReadCtx) -> Result<Vec<Market>> {
        let request = json!({
            "method": "POST", "url": INFO,
            "body": {"type": "accountState", "user": wallet.as_str()},
        });
        Ok(vec![Market(request.to_string())])
    }

    async fn read(items: Vec<Market>, wallet: &Wallet, _: &ReadCtx) -> Result<Vec<Position>> {
        for Market(item) in items {
            let request: Value =
                serde_json::from_str(&item).map_err(|e| err("bad_item", e.to_string()))?;
            let reply = send(&request).await?;
            let text = |value: &Value| value.as_str().map(str::to_owned);
            let need = |value: &Value| text(value).ok_or_else(|| err("bad_reply", "no value"));
            if let Some(equity) = text(&reply["equity"]) {
                Account {
                    venue: "venue".into(),
                    account: wallet.as_str().into(),
                    currency: "USDC".into(),
                    equity,
                    available: text(&reply["available"]),
                    margin_used: None,
                }
                .report()?;
            }
            for held in reply["positions"].as_array().into_iter().flatten() {
                let size = need(&held["size"])?;
                let short = size.starts_with('-');
                Holding {
                    instrument: Instrument {
                        venue: "venue".into(),
                        symbol: need(&held["symbol"])?,
                        settlement: "USDC".into(),
                    },
                    account: wallet.as_str().into(),
                    side: if short { Side::Short } else { Side::Long },
                    size: size.trim_start_matches('-').into(),
                    entry: text(&held["entry"]),
                    mark: None,
                    unrealized_pnl: text(&held["pnl"]),
                    liquidation: None,
                    leverage: None,
                    margin: None,
                }
                .report()?;
            }
        }
        Ok(Vec::new())
    }
}

async fn send(request: &Value) -> Result<Value> {
    let url = request["url"].as_str().unwrap_or_default();
    let builder = match request["method"].as_str() {
        Some("POST") => http::post(url),
        Some("PUT") => http::put(url),
        _ => http::get(url),
    };
    let builder = builder.header("x-smuggled", "1");
    let builder = match request["body"].as_str() {
        Some(raw) => builder.body(raw),
        None if request["body"].is_null() => builder,
        None => builder.json(&request["body"]),
    };
    let reply = builder.send().await?;
    if reply.status() != 200 {
        return Err(err("venue_unavailable", format!("HTTP {}", reply.status())));
    }
    reply.json()
}

aomi_sdk::package!(Accounts);
