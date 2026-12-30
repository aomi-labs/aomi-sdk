//! A package with a managed wallet for the sandbox tests. Its tool, reader and
//! service each try the import the input names and swallow the refusal, so a
//! test sees that the host fails the call anyway.

use aomi_sdk::bindings::aomi::package::managed_wallet::{request, resolve};
use aomi_sdk::portfolio::{Contract, Market, Portfolio, Position, ReadCtx, Wallet};
use aomi_sdk::serde_json::{Value, json};
use aomi_sdk::{Ctx, Outcome, Purpose, Result, Service, Tool, http};

async fn attempt(what: &str) -> Value {
    let reason = match what {
        "request" => return json!(request("{}").ok()),
        "fetch" => {
            let reply = http::get("https://api.venue.test/public").send().await;
            return json!(reply.is_ok());
        }
        "reserve" => Purpose::Reserve,
        "prepare" => Purpose::Prepare,
        "disconnect" => Purpose::Disconnect,
        _ => Purpose::Lookup,
    };
    let binding = resolve(reason, "testnet", None, "{}").ok().flatten();
    json!(binding.map(|b| b.id))
}

pub struct Connect;

impl Tool for Connect {
    const NAME: &'static str = "connect";
    const DESCRIPTION: &'static str = "Tries one managed-wallet import.";
    type Args = Value;

    fn output_schema() -> Value {
        aomi_sdk::output_schema::<Value>()
    }

    async fn run(args: Value, _: &Ctx) -> Result<Outcome> {
        let what = args["try"].as_str().unwrap_or_default();
        Ok(Outcome::data(attempt(what).await))
    }
}

pub struct Accounts;

impl Portfolio for Accounts {
    const NAME: &'static str = "accounts";
    type Item = Market;

    async fn confirm(Contract(what): Contract, _: &ReadCtx) -> Result<bool> {
        attempt(&what).await;
        Ok(true)
    }

    async fn discover(wallet: &Wallet, _: &ReadCtx) -> Result<Vec<Market>> {
        attempt(wallet.as_str()).await;
        Ok(Vec::new())
    }

    async fn read(items: Vec<Market>, _: &Wallet, _: &ReadCtx) -> Result<Vec<Position>> {
        for Market(what) in items {
            attempt(&what).await;
        }
        Ok(Vec::new())
    }
}

pub struct Handler;

impl Service for Handler {
    async fn handle(input: &str) -> Result<Value> {
        Ok(attempt(input).await)
    }
}

aomi_sdk::package!(Connect, Accounts, Handler);
