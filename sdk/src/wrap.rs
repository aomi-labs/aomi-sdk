//! Calls that carry other calls. A tool that puts steps other packages
//! prepared into one call lists a [`Wrap`] in `package!`, so the host can
//! open that call, check each step with its own package's rules and add the
//! wallet's permission for exactly those steps.
//!
//! Both functions are pure, like a guard: no HTTP, chain reads, secrets or
//! clock, and the same input always gives the same answer. The easiest way to
//! keep them honest is to read the call, build it again from what was read
//! and refuse any difference.
//!
//! ```rust,ignore
//! pub struct Batch;
//! impl Wrap for Batch {
//!     type Tool = RunTogether;
//!     fn open(call: &EvmCall, wallet: &str) -> Result<Opened> {
//!         let batch = Batched::read(call, wallet)?;
//!         Ok(Opened { steps: batch.steps, delegate: Some(HELPER.into()) })
//!     }
//!     fn seal(call: &EvmCall, wallet: &str, context: &[u8]) -> Result<EvmCall> {
//!         Ok(Batched::read(call, wallet)?.with(context).call())
//!     }
//! }
//! aomi_sdk::package!(RunTogether, Batch);
//! ```

use crate::Tool;
use crate::export::{Export, IsWrap};
use crate::{Result, err};

pub use crate::bindings::exports::aomi::package::wrap::Opened;
pub use crate::guard::EvmCall;

/// How to open and seal the calls of one tool.
pub trait Wrap {
    /// The tool that prepares these calls. The host fills its `steps` and
    /// `route` arguments (CONTRACT.md §2c).
    type Tool: Tool;

    /// Every call `wallet` itself makes inside `call`, in order, and who
    /// brings them. An error for a call that cannot be read completely, bytes
    /// left over included, and for one with no calls inside.
    fn open(call: &EvmCall, wallet: &str) -> Result<Opened>;

    /// `call` with the host's finished permission in its place, and nothing
    /// else changed. Leave it out where the wallet's own transaction is
    /// enough.
    fn seal(_call: &EvmCall, _wallet: &str, _context: &[u8]) -> Result<EvmCall> {
        Err(err("no_permission", "this call needs no permission"))
    }
}

impl<T: Wrap> Export<IsWrap> for T {
    fn wraps() -> Option<&'static str> {
        Some(<T::Tool as Tool>::NAME)
    }

    fn open(tool: &str, call: &EvmCall, wallet: &str) -> Option<Result<Opened>> {
        (tool == <T::Tool as Tool>::NAME).then(|| T::open(call, wallet))
    }

    fn seal(tool: &str, call: &EvmCall, wallet: &str, context: &[u8]) -> Option<Result<EvmCall>> {
        (tool == <T::Tool as Tool>::NAME).then(|| T::seal(call, wallet, context))
    }
}
