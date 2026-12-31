//! Guards for the sandbox tests: `recipient` checks a swap the way a package
//! does; the others try what a guard may not do. `Batch` opens the calls of
//! `run_together`; `Swapped`, `Endless` and `Empty` do it wrongly.

use std::collections::HashSet;

use aomi_sdk::alloy::sol_types::{self, SolCall, sol};
use aomi_sdk::guard::{Call, Guard, Report};
use aomi_sdk::wrap::{EvmCall, Opened, Wrap};
use aomi_sdk::{Ctx, Outcome, Result, Tool, err};

sol! {
    #![sol(alloy_sol_types = sol_types)]
    function swap(address to, uint256 amount);
    struct Step { address to; uint256 value; bytes data; }
    function run(bytes context, Step[] steps);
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

/// The tools whose calls are opened below. The tests make the calls.
macro_rules! tools {
    ($($tool:ident $name:literal),*) => {$(
        pub struct $tool;

        impl Tool for $tool {
            const NAME: &'static str = $name;
            const DESCRIPTION: &'static str = "Runs prepared steps together.";
            type Args = aomi_sdk::serde_json::Value;

            async fn run(_: Self::Args, _: &Ctx) -> Result<Outcome> {
                Err(err("unused", "the tests make the calls"))
            }
        }
    )*};
}
tools!(RunTogether "run_together", RunSwapped "run_swapped", RunEndless "run_endless", RunEmpty "run_empty");

fn read(call: &EvmCall) -> Result<runCall> {
    let run: runCall = call.decode()?;
    match run.abi_encode() == call.data {
        true => Ok(run),
        false => Err(err("call_undecoded", "bytes are left over")),
    }
}

fn opened(run: runCall, chain_id: u64) -> Opened {
    let step = |step: Step| EvmCall {
        chain_id,
        to: step.to.to_string().to_lowercase(),
        value: step.value.to_string(),
        data: step.data.to_vec(),
    };
    Opened {
        steps: run.steps.into_iter().map(step).collect(),
        delegate: Some("0x3333333333333333333333333333333333333333".into()),
    }
}

/// Opens and seals as it should.
pub struct Batch;

impl Wrap for Batch {
    type Tool = RunTogether;

    fn open(call: &EvmCall, _: &str) -> Result<Opened> {
        Ok(opened(read(call)?, call.chain_id))
    }

    fn seal(call: &EvmCall, _: &str, context: &[u8]) -> Result<EvmCall> {
        let mut run = read(call)?;
        run.context = context.to_vec().into();
        Ok(EvmCall {
            data: run.abi_encode(),
            ..call.clone()
        })
    }
}

/// Drops a step when it seals.
pub struct Swapped;

impl Wrap for Swapped {
    type Tool = RunSwapped;

    fn open(call: &EvmCall, wallet: &str) -> Result<Opened> {
        Batch::open(call, wallet)
    }

    fn seal(call: &EvmCall, _: &str, context: &[u8]) -> Result<EvmCall> {
        let mut run = read(call)?;
        run.context = context.to_vec().into();
        run.steps.pop();
        Ok(EvmCall {
            data: run.abi_encode(),
            ..call.clone()
        })
    }
}

/// Finds more steps than a call may carry, and takes no permission.
pub struct Endless;

impl Wrap for Endless {
    type Tool = RunEndless;

    fn open(call: &EvmCall, _: &str) -> Result<Opened> {
        Ok(Opened {
            steps: vec![call.clone(); 65],
            delegate: None,
        })
    }
}

/// Finds nothing inside.
pub struct Empty;

impl Wrap for Empty {
    type Tool = RunEmpty;

    fn open(_: &EvmCall, _: &str) -> Result<Opened> {
        Ok(Opened {
            steps: vec![],
            delegate: None,
        })
    }
}

aomi_sdk::package!(
    Recipient,
    Quoted,
    Clock,
    Spin,
    Grow,
    Order,
    Chatty,
    Lost,
    RunTogether,
    RunSwapped,
    RunEndless,
    RunEmpty,
    Batch,
    Swapped,
    Endless,
    Empty
);
