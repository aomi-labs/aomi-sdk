//! A keyless reader: current token prices from DefiLlama.

use std::collections::BTreeMap;

use aomi_sdk::{Ctx, Outcome, Result, Tool, err, http, output_schema};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, schemars::JsonSchema)]
pub struct PriceArgs {
    /// DefiLlama coin ids, e.g. `coingecko:ethereum` or `ethereum:0xA0b8…`.
    coins: Vec<String>,
}

/// What the tool returns, and all it reads of DefiLlama's reply.
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
pub struct Prices {
    /// By coin id; a coin DefiLlama does not know is left out.
    coins: BTreeMap<String, Coin>,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
pub struct Coin {
    symbol: String,
    /// US dollars.
    price: f64,
    /// DefiLlama's confidence in the price, 0 to 1.
    confidence: Option<f64>,
}

pub struct Price;

impl Tool for Price {
    const NAME: &'static str = "price";
    const DESCRIPTION: &'static str = "Current USD price of one or more coins from DefiLlama.";
    type Args = PriceArgs;

    fn output_schema() -> serde_json::Value {
        output_schema::<Prices>()
    }

    async fn run(args: PriceArgs, _ctx: &Ctx) -> Result<Outcome> {
        if args.coins.is_empty() {
            return Err(err("invalid_args", "name at least one coin"));
        }
        let url = format!(
            "https://coins.llama.fi/prices/current/{}",
            args.coins.join(",")
        );
        let reply = http::get(url).send().await?;
        if reply.status() != 200 {
            return Err(err(
                "upstream_status",
                format!("DefiLlama answered {}", reply.status()),
            ));
        }
        Ok(Outcome::data(reply.json::<Prices>()?))
    }
}

aomi_sdk::package!(Price);

#[cfg(test)]
mod tests {
    #[test]
    fn price() {
        aomi_sdk::testing::run_fixture!("fixtures/price.json");
    }

    #[test]
    fn every_fixture() {
        aomi_sdk::testing::run_fixtures!("fixtures");
    }
}
