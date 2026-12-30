//! A keyed reader: Jupiter prices. The host injects the builder's
//! `JUPITER_API_KEY` as the `x-api-key` header; the package never sees it.

use std::collections::BTreeMap;

use aomi_sdk::{Ctx, Outcome, Result, Tool, err, http, output_schema, secrets};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const KEY: &str = "JUPITER_API_KEY";

#[derive(Deserialize, schemars::JsonSchema)]
pub struct PriceArgs {
    /// Solana token mint addresses.
    ids: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Prices {
    /// Jupiter's price entry by mint, as Jupiter sends it.
    prices: BTreeMap<String, Value>,
    /// The number of the HTTP record the prices come from.
    record: u32,
}

pub struct Price;

impl Tool for Price {
    const NAME: &'static str = "price";
    const DESCRIPTION: &'static str = "Current USD price of Solana tokens from Jupiter.";
    type Args = PriceArgs;

    fn output_schema() -> Value {
        output_schema::<Prices>()
    }

    async fn run(args: PriceArgs, _ctx: &Ctx) -> Result<Outcome> {
        if !secrets::has(KEY) {
            return Err(err(
                "secret_missing",
                "the package's Jupiter API key (JUPITER_API_KEY) is not set",
            ));
        }
        if args.ids.is_empty() {
            return Err(err("invalid_args", "name at least one mint"));
        }
        let reply = http::get("https://api.jup.ag/price/v3")
            .query(&[("ids", args.ids.join(","))])
            .send()
            .await?;
        let record = reply.record()?;
        if reply.status() != 200 {
            return Err(err(
                "upstream_status",
                format!("Jupiter answered {} (record {record})", reply.status()),
            ));
        }
        let prices = reply.json()?;
        Ok(Outcome::data(Prices { prices, record }))
    }
}

aomi_sdk::package!(Price);

#[cfg(test)]
mod tests {
    // The host injects the key as `x-api-key`; the fixture checks the header.
    #[test]
    fn fixtures() {
        aomi_sdk::testing::run_fixtures!("fixtures");
    }
}
