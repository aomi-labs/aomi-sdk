//! Exact arithmetic for the order preview and the host's independent check.
//! Only observed market data and original tool inputs belong here.
use crate::Result;
use rust_decimal::{Decimal, RoundingStrategy};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarketRules {
    Hyperliquid,
    Lighter,
}

pub fn number(input: &str) -> Result<Decimal> {
    let digits = input.strip_prefix('-').unwrap_or(input);
    if input.len() > 32 || !digits.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
        return Err("Expected an exact decimal string");
    }
    Decimal::from_str_exact(input).map_err(|_| "Invalid decimal amount")
}

pub fn positive(input: &str) -> Result<Decimal> {
    let value = number(input)?;
    if value <= Decimal::ZERO {
        return Err("Expected a positive amount");
    }
    Ok(value)
}

impl MarketRules {
    /// Round toward the inside of a user's bound. Hyperliquid allows any
    /// integer price, otherwise at most five significant figures.
    pub fn price(self, places: u32, price: Decimal, buy: bool) -> Result<Decimal> {
        if places > 12 || price <= Decimal::ZERO {
            return Err("Invalid market price or precision");
        }
        let places = if self == Self::Hyperliquid && !price.is_integer() {
            let digits = price.mantissa().unsigned_abs().ilog10() as i32 + 1 - price.scale() as i32;
            places.min((5 - digits).max(0) as u32)
        } else {
            places
        };
        let direction = if buy {
            RoundingStrategy::ToNegativeInfinity
        } else {
            RoundingStrategy::ToPositiveInfinity
        };
        let price = price.round_dp_with_strategy(places, direction);
        if price <= Decimal::ZERO {
            return Err("Price is below the market tick");
        }
        Ok(price)
    }

    pub fn bound(
        self,
        places: u32,
        mid: Decimal,
        buy: bool,
        limit: Option<&str>,
        slippage_bps: Option<u32>,
    ) -> Result<Decimal> {
        let price = match (limit, slippage_bps) {
            (Some(p), None) => positive(p)?,
            (None, Some(bps)) if bps <= 1000 => {
                let factor = if buy { 10000 + bps } else { 10000 - bps };
                mid.checked_mul(Decimal::new(i64::from(factor), 4))
                    .ok_or("Amount too large")?
            }
            _ => return Err("Provide a limit price or a market slippage bound of 0 to 1000 bps"),
        };
        self.price(places, price, buy)
    }
}

/// Before rounding to lots. For a limit, use the actual tick-rounded price.
/// A market buy reserves for its worst price and a sell uses the mark.
pub fn order_size(
    size: Option<&str>,
    notional_usd: Option<&str>,
    margin_usd: Option<&str>,
    leverage: Option<u32>,
    limit: bool,
    mid: Decimal,
    price: Decimal,
) -> Result<Decimal> {
    let budget = match (size, notional_usd, margin_usd) {
        (Some(amount), None, None) => return positive(amount),
        (None, Some(usd), None) => positive(usd)?,
        (None, None, Some(usd)) => {
            let leverage = leverage
                .filter(|v| *v > 0)
                .ok_or("Margin sizing requires explicit leverage")?;
            positive(usd)?
                .checked_mul(Decimal::from(leverage))
                .ok_or("Amount too large")?
        }
        _ => return Err("Choose one of size, notional_usd or margin_usd"),
    };
    let reference = if limit { price } else { mid.max(price) };
    budget
        .checked_div(reference)
        .ok_or("Missing price or invalid denominator")
}

/// Before rounding to lots. A close is always reduce-only.
pub fn close_size(open: Decimal, size: Option<&str>, fraction: Option<&str>) -> Result<Decimal> {
    let open = open.abs();
    let size = match (size, fraction) {
        (None, None) => open,
        (Some(size), None) => positive(size)?,
        (None, Some(fraction)) => open
            .checked_mul(positive(fraction)?)
            .ok_or("Amount too large")?,
        _ => return Err("Provide either size or fraction"),
    };
    if size > open {
        return Err("Close amount exceeds open size");
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use MarketRules::{Hyperliquid, Lighter};

    #[test]
    fn buys_round_down_and_sells_round_up_at_each_venues_precision() {
        let mid = positive("1525.67").unwrap();
        for (rules, buy, buy_price) in [
            (Hyperliquid, true, "1533.2"),
            (Hyperliquid, false, "1518.1"),
            (Lighter, true, "1533.29"),
            (Lighter, false, "1518.05"),
        ] {
            assert_eq!(
                rules.bound(2, mid, buy, None, Some(50)).unwrap(),
                positive(buy_price).unwrap()
            );
        }
        assert!(
            Hyperliquid
                .bound(4, mid, true, Some("4"), Some(20))
                .is_err()
        );
    }

    #[test]
    fn no_implicit_leverage_or_ambiguous_size() {
        let mid = Decimal::from(100);
        let price = Decimal::from(101);
        assert!(order_size(None, None, Some("10"), None, false, mid, price).is_err());
        assert!(order_size(Some("1"), Some("100"), None, None, false, mid, price).is_err());
        let size = order_size(None, None, Some("10"), Some(5), false, mid, price).unwrap();
        assert_eq!(size.trunc_with_scale(2), positive("0.49").unwrap());
        assert_eq!(
            close_size(-mid, None, Some("0.5")).unwrap(),
            Decimal::from(50)
        );
        assert!(close_size(mid, None, Some("1.01")).is_err());
    }
}
