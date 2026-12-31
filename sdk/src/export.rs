//! What `package!` lists: each entry is a [`Tool`], a position reader
//! ([`crate::portfolio::Portfolio`]), a guard ([`crate::guard::Guard`]) or a
//! wrap ([`crate::wrap::Wrap`]), told apart by the trait it implements.
//!
//! [`Export`] is implemented for every `Tool` with the marker [`IsTool`], for
//! every `Portfolio` with [`IsReader`], for every `Guard` with [`IsGuard`]
//! and for every `Wrap` with [`IsWrap`]. `package!` names an entry as `<T as Export<_>>`, so the
//! compiler picks the one impl whose bound `T` meets. A type that is two of
//! them is ambiguous and does not compile; a type that is none does not
//! compile either:
//!
//! ```compile_fail
//! // error[E0277]: the trait bound `Neither: Export<_>` is not satisfied
//! pub struct Neither;
//! aomi_sdk::package!(Neither);
//! ```
//!
//! ```compile_fail
//! // error[E0283]: type annotations needed: multiple impls satisfying `Both: Export<_>`
//! use aomi_sdk::alloy::primitives::Address;
//! use aomi_sdk::portfolio::{Portfolio, Position, ReadCtx, Wallet};
//! pub struct Both;
//! impl aomi_sdk::Tool for Both {
//!     const NAME: &'static str = "both";
//!     const DESCRIPTION: &'static str = "Both.";
//!     type Args = aomi_sdk::serde_json::Value;
//!     async fn run(_: Self::Args, _: &aomi_sdk::Ctx) -> aomi_sdk::Result<aomi_sdk::Outcome> {
//!         unimplemented!()
//!     }
//! }
//! impl Portfolio for Both {
//!     const NAME: &'static str = "both";
//!     type Item = Address;
//!     async fn read(_: Vec<Address>, _: &Wallet, _: &ReadCtx) -> aomi_sdk::Result<Vec<Position>> {
//!         Ok(vec![])
//!     }
//! }
//! aomi_sdk::package!(Both);
//! ```

use crate::bindings::aomi::package::types::{
    Item, Outcome as WitOutcome, Position, ReaderDef, ToolDef,
};
use crate::guard::{Call, EvmCall, Report};
use crate::portfolio::ReadCtx;
use crate::wrap::Opened;
use crate::{Ctx, Result, Tool};

/// A service handler is deliberately absent from the model's tool list.
/// The host invokes it on an isolated instance of the reviewed component.
pub trait Service {
    async fn handle(input: &str) -> Result<serde_json::Value>;
}

pub struct IsService;

impl<T: Service> Export<IsService> for T {
    async fn call_tool(name: &str, args: &str, _: &Ctx) -> Option<Result<WitOutcome>> {
        if name != "@service" {
            return None;
        }
        Some(
            T::handle(args)
                .await
                .and_then(|v| crate::Outcome::data(v).wit()),
        )
    }
}

/// Marker for [`Export`] on a [`Tool`].
pub struct IsTool;
/// Marker for [`Export`] on a position reader.
pub struct IsReader;
/// Marker for [`Export`] on a guard.
pub struct IsGuard;
/// Marker for [`Export`] on a wrap.
pub struct IsWrap;

/// One entry of `package!`. Every entry point answers `None` when the call is
/// not for this entry (another kind, or another name).
pub trait Export<Marker> {
    fn tool() -> Option<ToolDef> {
        None
    }

    fn reader() -> Option<ReaderDef> {
        None
    }

    fn guard() -> Option<&'static str> {
        None
    }

    fn check(_guard: &str, _call: &Call) -> Option<Result<Report>> {
        None
    }

    /// The tool whose calls it opens.
    fn wraps() -> Option<&'static str> {
        None
    }

    fn open(_tool: &str, _call: &EvmCall, _wallet: &str) -> Option<Result<Opened>> {
        None
    }

    fn seal(
        _tool: &str,
        _call: &EvmCall,
        _wallet: &str,
        _context: &[u8],
    ) -> Option<Result<EvmCall>> {
        None
    }

    async fn call_tool(_name: &str, _args: &str, _ctx: &Ctx) -> Option<Result<WitOutcome>> {
        None
    }

    async fn confirm(_reader: &str, _contract: &str, _ctx: &ReadCtx) -> Option<Result<bool>> {
        None
    }

    async fn discover(_reader: &str, _wallet: &str, _ctx: &ReadCtx) -> Option<Result<Vec<Item>>> {
        None
    }

    async fn read(
        _reader: &str,
        _items: &[Item],
        _wallet: &str,
        _ctx: &ReadCtx,
    ) -> Option<Result<Vec<Position>>> {
        None
    }
}

impl<T: Tool> Export<IsTool> for T {
    fn tool() -> Option<ToolDef> {
        Some(ToolDef::of::<T>())
    }

    async fn call_tool(name: &str, args: &str, ctx: &Ctx) -> Option<Result<WitOutcome>> {
        if name != T::NAME {
            return None;
        }
        Some(crate::tool::call::<T>(args, ctx).await)
    }
}
