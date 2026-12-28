//! Guards for the sandbox tests: `recipient` checks a swap the way a package
//! does; the others try what a guard may not do.

use std::collections::HashSet;

use aomi_sdk::alloy::sol_types::{self, sol};
use aomi_sdk::guard::{Call, Guard, Report};
use aomi_sdk::{Result, err};

sol! {
    #![sol(alloy_sol_types = sol_types)]
    function swap(address to, uint256 amount);
}

/// The swap pays the wallet; an amount above the quoted one is a gap.
pub struct Recipient;

impl Guard for Recipient {
    const NAME: &'static str = "recipient";

    fn check(call: &Call, report: &mut Report) -> Result<()> {
        let swap = call.evm()?.decode::<swapCall>()?;
        report.wallet(call, swap.to, "The recipient");
        report.says("Paid to your wallet");
        match &call.quote {
            Some(quote) if quote.json()?["amount"] == swap.amount.to_string() => {}
            Some(_) => report.block("The amount is not the quoted one"),
            None => report.gap("The quote was not recorded"),
        }
        Ok(())
    }
}

/// Knows each Solana instruction the quote proposed, whoever it pays.
pub struct Quoted;

impl Guard for Quoted {
    const NAME: &'static str = "quoted";

    fn check(call: &Call, report: &mut Report) -> Result<()> {
        let quoted = call.quote.iter().flat_map(|quote| &quote.transactions);
        let quoted: Vec<_> = quoted.flatten().map(|ix| (&ix.program, &ix.data)).collect();
        for (at, ix) in call.svm()?.instructions.iter().enumerate() {
            match quoted.contains(&(&ix.program, &ix.data)) {
                true => report.known.push(at as u32),
                false => report.gap(format!("Instruction {at} is not in the quote")),
            }
        }
        Ok(())
    }
}

/// Reads a clock.
pub struct Clock;

impl Guard for Clock {
    const NAME: &'static str = "clock";

    fn check(_: &Call, report: &mut Report) -> Result<()> {
        report.warn(format!("{:?}", std::time::SystemTime::now()));
        Ok(())
    }
}

/// Never ends.
pub struct Spin;

impl Guard for Spin {
    const NAME: &'static str = "spin";

    fn check(call: &Call, _: &mut Report) -> Result<()> {
        let mut n = call.now;
        while std::hint::black_box(n) != u64::MAX {
            n = n.wrapping_mul(3) & !1;
        }
        Ok(())
    }
}

/// Takes more memory than it may.
pub struct Grow;

impl Guard for Grow {
    const NAME: &'static str = "grow";

    fn check(_: &Call, _: &mut Report) -> Result<()> {
        std::hint::black_box(vec![1u8; 128 << 20]);
        Ok(())
    }
}

/// Iterates a hash set, whose order is random outside a guard.
pub struct Order;

impl Guard for Order {
    const NAME: &'static str = "order";

    fn check(_: &Call, report: &mut Report) -> Result<()> {
        let set: HashSet<u32> = (0..50).collect();
        report.warn(format!("{set:?}"));
        Ok(())
    }
}

/// Says more than a report holds.
pub struct Chatty;

impl Guard for Chatty {
    const NAME: &'static str = "chatty";

    fn check(_: &Call, report: &mut Report) -> Result<()> {
        (0..100).for_each(|n| report.gap(n.to_string()));
        Ok(())
    }
}

/// Cannot read the call.
pub struct Lost;

impl Guard for Lost {
    const NAME: &'static str = "lost";

    fn check(_: &Call, _: &mut Report) -> Result<()> {
        Err(err("call_undecoded", "not a call this guard knows"))
    }
}

aomi_sdk::package!(Recipient, Quoted, Clock, Spin, Grow, Order, Chatty, Lost);
