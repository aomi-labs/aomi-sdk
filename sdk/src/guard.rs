//! Guards: a package's own checks of a call to its contracts, written in
//! Rust when the checks in `aomi.yaml` cannot say it. A guard implements
//! [`Guard`], is listed in `package!` beside the tools, and a contract names
//! it with `calls.<label>.guard`.
//!
//! The host runs it when an agent prepares the call, so the agent can fix its
//! mistake, and again right before the call is signed. It is a pure function
//! of [`Call`]: no HTTP, chain reads, secrets or clock. What it needs from a
//! venue is the reply the package's own tool got ([`Quote`]).
//!
//! On EVM it runs on every call to the contract, also of a function that
//! `aomi.yaml` does not list. Such a function counts as checked only where
//! the guard [`says`](Report::says) what it made sure of.
//!
//! ```rust,ignore
//! pub struct Router;
//! impl Guard for Router {
//!     const NAME: &'static str = "router";
//!     fn check(call: &Call, report: &mut Report) -> Result<()> {
//!         let swap: exactInputSingleCall = call.evm()?.decode()?;
//!         report.wallet(call, swap.params.recipient, "The swap's recipient");
//!         report.says("Paid to your wallet");
//!         Ok(())
//!     }
//! }
//! aomi_sdk::package!(Swap, Router);
//! ```

use crate::export::{Export, IsGuard};
use crate::{Result, err};

pub use crate::bindings::exports::aomi::package::guard::{
    Account, Call, EvmCall, Finding, Instruction, Operation, Quote, Report, Severity,
    SvmTransaction,
};

/// One guard, by the name `aomi.yaml` uses.
pub trait Guard {
    /// Short name, `[a-z0-9_]`, unique in the package.
    const NAME: &'static str;

    /// Checks `call` and writes what it found into `report`. An empty report
    /// says the call is right in every respect. An error says the guard
    /// could not read the call: it then waits for the person.
    fn check(call: &Call, report: &mut Report) -> Result<()>;
}

impl<T: Guard> Export<IsGuard> for T {
    fn guard() -> Option<&'static str> {
        Some(T::NAME)
    }

    fn check(guard: &str, call: &Call) -> Option<Result<Report>> {
        (guard == T::NAME).then(|| T::report(call))
    }
}

/// Runs a guard as the host does, for a package's own tests.
pub trait GuardExt: Guard {
    fn report(call: &Call) -> Result<Report> {
        let mut report = Report::default();
        Self::check(call, &mut report)?;
        Ok(report)
    }
}

impl<T: Guard> GuardExt for T {}

impl Call {
    /// The EVM call; an error for a Solana transaction.
    pub fn evm(&self) -> Result<&EvmCall> {
        match &self.operation {
            Operation::Evm(call) => Ok(call),
            Operation::Svm(_) => Err(err("call_family", "not an EVM call")),
        }
    }

    /// The Solana transaction; an error for an EVM call.
    pub fn svm(&self) -> Result<&SvmTransaction> {
        match &self.operation {
            Operation::Svm(tx) => Ok(tx),
            Operation::Evm(_) => Err(err("call_family", "not a Solana transaction")),
        }
    }

    /// Whether `address` is one of the person's own wallets.
    pub fn owns(&self, address: &str) -> bool {
        self.wallets.iter().any(|own| match own.starts_with("0x") {
            true => own.eq_ignore_ascii_case(address),
            false => own == address,
        })
    }

    /// The signer as an EVM address.
    #[cfg(feature = "evm")]
    pub fn wallet(&self) -> Result<alloy_primitives::Address> {
        (self.wallet.parse()).map_err(|_| {
            err(
                "wallet_family",
                format!("{} is not an EVM address", self.wallet),
            )
        })
    }
}

impl Quote {
    pub fn json(&self) -> Result<serde_json::Value> {
        Ok(serde_json::from_str(&self.body)?)
    }

    /// Whether the venue quoted `tx`: the same calls, in the same order. The
    /// host sets the compute limit and network fee, so those may differ.
    /// `None` when no transaction was quoted or an address is unknown.
    pub fn holds(&self, tx: &SvmTransaction) -> Option<bool> {
        let tx = calls(&tx.instructions)?;
        let quoted: Vec<_> = (self.transactions.iter())
            .map(|ixs| calls(ixs))
            .collect::<Option<_>>()?;
        (!quoted.is_empty()).then(|| quoted.contains(&tx))
    }
}

/// Each instruction's program, data and account addresses.
type Calls<'a> = Vec<(&'a str, &'a [u8], Vec<&'a str>)>;

fn calls(ixs: &[Instruction]) -> Option<Calls<'_>> {
    ixs.iter()
        .filter(|ix| ix.program != "ComputeBudget111111111111111111111111111111")
        .map(|ix| {
            let accounts = ix.accounts.iter().map(|a| a.address.as_deref());
            Some((&*ix.program, &*ix.data, accounts.collect::<Option<_>>()?))
        })
        .collect()
}

impl EvmCall {
    pub fn selector(&self) -> Option<[u8; 4]> {
        self.data.get(..4)?.try_into().ok()
    }

    /// The call's arguments as `C`; an error for another function.
    #[cfg(feature = "evm")]
    pub fn decode<C: alloy_sol_types::SolCall>(&self) -> Result<C> {
        C::abi_decode(&self.data)
            .map_err(|e| err("call_undecoded", format!("{}: {e}", C::SIGNATURE)))
    }

    /// The native value it sends.
    #[cfg(feature = "evm")]
    pub fn value(&self) -> Result<alloy_primitives::U256> {
        (self.value.parse()).map_err(|_| err("call_undecoded", "value is not a number"))
    }
}

impl Report {
    fn find(&mut self, severity: Severity, message: String) {
        self.findings.push(Finding { severity, message });
    }

    /// Refuses the call: an agent does not make it on its own.
    pub fn block(&mut self, message: impl Into<String>) {
        self.find(Severity::Block, message.into());
    }

    /// Tells the agent and the person, and lets the call go.
    pub fn warn(&mut self, message: impl Into<String>) {
        self.find(Severity::Warn, message.into());
    }

    /// Blocks with `message` unless `holds`.
    pub fn ensure(&mut self, holds: bool, message: impl Into<String>) {
        if !holds {
            self.block(message);
        }
    }

    /// Something the guard could not make sure of.
    pub fn gap(&mut self, message: impl Into<String>) {
        self.gaps.push(message.into());
    }

    /// What it made sure of, in a few words for the person. Only for a call
    /// that is right as a whole: it makes a function the contract does not
    /// list count as checked.
    pub fn says(&mut self, words: impl Into<String>) {
        self.says = Some(words.into());
    }

    /// Blocks unless `address` is the signer. `what` starts the sentence:
    /// `"The swap's recipient"`.
    #[cfg(feature = "evm")]
    pub fn wallet(&mut self, call: &Call, address: alloy_primitives::Address, what: &str) {
        self.ensure(
            call.wallet().is_ok_and(|wallet| wallet == address),
            format!("{what} is {address}, not this wallet"),
        );
    }
}

#[expect(clippy::derivable_impls, reason = "the record is generated")]
impl Default for Report {
    fn default() -> Self {
        Self {
            findings: Vec::new(),
            gaps: Vec::new(),
            says: None,
            known: Vec::new(),
        }
    }
}
