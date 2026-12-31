//! # aomi-sdk
//!
//! The guest SDK for Aomi packages. A package is a WebAssembly component for
//! the `aomi:package@2.7.0` world (contract version 2), built for
//! `wasm32-wasip2`. The backend loads it into a sandbox and calls its tools.
//!
//! ```rust,ignore
//! use aomi_sdk::{Ctx, Outcome, Result, Tool, http};
//!
//! #[derive(serde::Deserialize, schemars::JsonSchema)]
//! pub struct PriceArgs { coins: String }
//!
//! pub struct Price;
//! impl Tool for Price {
//!     const NAME: &'static str = "price";
//!     const DESCRIPTION: &'static str = "Current USD price of coins.";
//!     type Args = PriceArgs;
//!     async fn run(args: PriceArgs, _ctx: &Ctx) -> Result<Outcome> {
//!         let url = format!("https://coins.llama.fi/prices/current/{}", args.coins);
//!         let body: serde_json::Value = http::get(url).send().await?.json()?;
//!         Ok(Outcome::data(body))
//!     }
//! }
//!
//! aomi_sdk::package!(Price);
//! ```
//!
//! The crate compiles natively too, so tools can be tested with `cargo test`.
//! Off the sandbox the host imports (`http`, `chain`, `simulation`, `secrets`,
//! `log`) are served by a mock on the test's thread: with feature `testing`,
//! `testing::run_fixture!("fixtures/<case>.json")` runs a whole call against a
//! recorded fixture (the format in `fixture`, the same file the sandbox runs).
//! Called natively with no mock in place, they panic. [`testing::ctx`] builds a
//! call context.
#![allow(async_fn_in_trait)]

pub mod chain;
mod ctx;
mod export;
pub use export::Service;

/// Send a structured request during an isolated service invocation. No
/// signature, access token or secret is returned to the component.
pub fn service_request(command: &str) -> Result<String> {
    #[cfg(target_arch = "wasm32")]
    {
        bindings::aomi::package::managed_wallet::request(command)
            .map_err(|e| err(&e.code, e.message))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        testing::host::service_request(command).map_err(|e| err(&e.code, e.message))
    }
}

#[cfg(feature = "fixture")]
pub mod fixture;
pub mod guard;
pub mod http;
mod outcome;
pub mod portfolio;
pub mod secrets;
pub mod simulation;
#[cfg(feature = "svm")]
pub mod svm;
pub mod testing;
mod tool;
pub mod trace;
pub mod wrap;

/// The WIT bindings of `wit/` (aomi:package 2.7.0).
#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "wit",
        world: "guarded-package",
        generate_all,
        pub_export_macro: true,
        default_bindings_module: "aomi_sdk::bindings",
    });
}

use bindings::aomi::package::types;

/// Log lines for the operator (not the model): at most 64 per call, 1 KiB each.
pub mod log {
    pub use crate::bindings::aomi::package::log::Level;

    /// Emits one line. Natively it goes to the test's mock host, or stderr.
    pub fn emit(level: Level, message: &str) {
        #[cfg(target_arch = "wasm32")]
        crate::bindings::aomi::package::log::emit(level, message);
        #[cfg(not(target_arch = "wasm32"))]
        crate::testing::host::log(level, message);
    }
}
pub use bindings::aomi::package::managed_wallet::{Binding, BindingStatus, Purpose};
pub use ctx::Continuation;
pub use outcome::Outcome;
pub use tool::Tool;
pub use trace::Trace;
pub use types::{Chain, Erc191Domain, SignRequest, SvmMessageDomain, Wallet, WalletKind};

// The contract's types under the names packages use. Each is the WIT record
// itself, so these are names, not wrappers.

/// An image for the model, attached with [`Outcome::image`]: `Image::png(bytes).caption(..)`.
#[doc(inline)]
pub use types::Attachment as Image;
/// The context of one tool call: ids, wallets and chains in scope, the continuation.
#[doc(inline)]
pub use types::CallContext as Ctx;
/// A chain family: EVM or SVM. [`Ctx::wallet`] takes one.
#[doc(inline)]
pub use types::ChainFamily as Family;
/// One transaction of an [`Outcome::stage`]: `StageTx::evm(args)`, `svm_ix` or `svm_tx`.
#[doc(inline)]
pub use types::PreparedTx as StageTx;
/// Who can call a tool: the model, or only direct callers ([`Tool::AUDIENCE`]).
#[doc(inline)]
pub use types::ToolAudience;
/// A package error; build one with [`err`].
#[doc(inline)]
pub use types::ToolError as Error;

pub use schemars;
pub use serde_json;

/// The alloy crates [`chain::Evm::provider`] is built on, at the SDK's pins.
#[cfg(feature = "evm")]
pub mod alloy {
    pub use alloy_primitives as primitives;
    pub use alloy_provider as provider;
    pub use alloy_rpc_types_eth as rpc;
    pub use alloy_sol_types as sol_types;
}

pub use aomi_sdk_macros::contracts;
#[doc(hidden)]
pub use aomi_sdk_macros::package_contracts as __package_contracts;

/// The `aomi:package` major this SDK implements; `describe()` reports it
/// as the manifest's `contract`. `package.engine` in `aomi.yaml` is the
/// range of `aomi:package` versions a package accepts.
pub const WORLD: u32 = 2;

/// A tool result: the outcome, or a package error the model sees as `[code] message`.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A package error. `code` is `[a-z0-9_]`, at most 64 bytes.
pub fn err(code: &str, message: impl Into<String>) -> Error {
    Error {
        code: code.into(),
        message: message.into(),
    }
}

impl From<types::HostError> for Error {
    fn from(e: types::HostError) -> Self {
        err(&e.code, e.message)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        err("invalid_json", e.to_string())
    }
}

#[doc(hidden)]
pub mod __private {
    pub use crate::export::Export;
    #[cfg(not(target_arch = "wasm32"))]
    pub use crate::testing::block_on;
    pub use crate::tool::call;
    #[cfg(target_arch = "wasm32")]
    pub use wstd::runtime::block_on;

    const MARK: &[u8] = concat!("aomi-sdk-version:", env!("CARGO_PKG_VERSION"), ";").as_bytes();

    /// The SDK mark `package!` puts in the component: `aomi-sdk-version:<this
    /// SDK's version>;`, read by `aomi-build-core` into the release's
    /// provenance.
    pub const SDK_MARK: [u8; MARK.len()] = {
        let mut mark = [0; MARK.len()];
        let mut i = 0;
        while i < MARK.len() {
            mark[i] = MARK[i];
            i += 1;
        }
        mark
    };
}

/// Exports the package: one flat list of its tools ([`Tool`]), position
/// readers ([`portfolio::Portfolio`]), guards ([`guard::Guard`]) and wraps
/// ([`wrap::Wrap`]), told apart by the trait each implements. `describe`
/// reports the tools and readers, the guard and wrap interfaces their own
/// names; every call dispatches by short name. It also brings in the contract types of
/// `generated/descriptor.json` when the crate has one (what `contracts!()`
/// does). Use it once per package crate. With an empty list (a text-only
/// package) `describe` lists nothing and every call is unknown.
#[macro_export]
macro_rules! package {
    ($($item:ty),* $(,)?) => {
        $crate::__package_contracts!();

        /// The package's WIT guest, generated by `aomi_sdk::package!`.
        pub struct AomiPackage;

        impl $crate::bindings::Guest for AomiPackage {
            fn describe() -> $crate::bindings::aomi::package::types::Manifest {
                let mut tools = ::std::vec::Vec::new();
                let mut readers = ::std::vec::Vec::new();
                $(
                    tools.extend(<$item as $crate::__private::Export<_>>::tool());
                    readers.extend(<$item as $crate::__private::Export<_>>::reader());
                )*
                $crate::bindings::aomi::package::types::Manifest {
                    contract: $crate::WORLD,
                    tools,
                    readers,
                }
            }

            fn call_tool(
                name: String,
                args: String,
                ctx: $crate::Ctx,
            ) -> $crate::Result<$crate::bindings::aomi::package::types::Outcome> {
                $crate::__private::block_on(async move {
                    let _ = (&args, &ctx);
                    $(
                        if let Some(r) =
                            <$item as $crate::__private::Export<_>>::call_tool(&name, &args, &ctx).await
                        {
                            return r;
                        }
                    )*
                    Err($crate::err("unknown_tool", format!("no tool named `{name}`")))
                })
            }
        }

        impl $crate::bindings::exports::aomi::package::reader::Guest for AomiPackage {
            fn confirm(
                reader: String,
                contract: String,
                ctx: $crate::bindings::aomi::package::types::ReadContext,
            ) -> $crate::Result<bool> {
                let ctx = $crate::portfolio::ReadCtx::from(ctx);
                $crate::__private::block_on(async move {
                    let _ = (&contract, &ctx);
                    $(
                        if let Some(r) =
                            <$item as $crate::__private::Export<_>>::confirm(&reader, &contract, &ctx).await
                        {
                            return r;
                        }
                    )*
                    Err($crate::err("unknown_reader", format!("no reader named `{reader}`")))
                })
            }

            fn discover(
                reader: String,
                wallet: String,
                ctx: $crate::bindings::aomi::package::types::ReadContext,
            ) -> $crate::Result<Vec<$crate::portfolio::Item>> {
                let ctx = $crate::portfolio::ReadCtx::from(ctx);
                $crate::__private::block_on(async move {
                    let _ = (&wallet, &ctx);
                    $(
                        if let Some(r) =
                            <$item as $crate::__private::Export<_>>::discover(&reader, &wallet, &ctx).await
                        {
                            return r;
                        }
                    )*
                    Err($crate::err("unknown_reader", format!("no reader named `{reader}`")))
                })
            }

            fn read(
                reader: String,
                items: Vec<$crate::portfolio::Item>,
                wallet: String,
                ctx: $crate::bindings::aomi::package::types::ReadContext,
            ) -> $crate::Result<Vec<$crate::portfolio::Position>> {
                let ctx = $crate::portfolio::ReadCtx::from(ctx);
                $crate::__private::block_on(async move {
                    let _ = (&items, &wallet, &ctx);
                    $(
                        if let Some(r) =
                            <$item as $crate::__private::Export<_>>::read(&reader, &items, &wallet, &ctx).await
                        {
                            return r;
                        }
                    )*
                    Err($crate::err("unknown_reader", format!("no reader named `{reader}`")))
                })
            }
        }

        impl $crate::bindings::exports::aomi::package::guard::Guest for AomiPackage {
            fn names() -> Vec<String> {
                let mut names = ::std::vec::Vec::new();
                $(
                    names.extend(
                        <$item as $crate::__private::Export<_>>::guard().map(String::from),
                    );
                )*
                names
            }

            fn check(
                guard: String,
                call: $crate::guard::Call,
            ) -> $crate::Result<$crate::guard::Report> {
                let _ = &call;
                $(
                    if let Some(r) = <$item as $crate::__private::Export<_>>::check(&guard, &call) {
                        return r;
                    }
                )*
                Err($crate::err("unknown_guard", format!("no guard named `{guard}`")))
            }
        }

        impl $crate::bindings::exports::aomi::package::wrap::Guest for AomiPackage {
            fn tools() -> Vec<String> {
                let mut tools = ::std::vec::Vec::new();
                $(
                    tools.extend(
                        <$item as $crate::__private::Export<_>>::wraps().map(String::from),
                    );
                )*
                tools
            }

            fn open(
                tool: String,
                call: $crate::wrap::EvmCall,
                wallet: String,
            ) -> $crate::Result<$crate::wrap::Opened> {
                let _ = (&call, &wallet);
                $(
                    if let Some(r) =
                        <$item as $crate::__private::Export<_>>::open(&tool, &call, &wallet)
                    {
                        return r;
                    }
                )*
                Err($crate::err("unknown_wrap", format!("`{tool}` carries no other calls")))
            }

            fn seal(
                tool: String,
                call: $crate::wrap::EvmCall,
                wallet: String,
                context: Vec<u8>,
            ) -> $crate::Result<$crate::wrap::EvmCall> {
                let _ = (&call, &wallet, &context);
                $(
                    if let Some(r) =
                        <$item as $crate::__private::Export<_>>::seal(&tool, &call, &wallet, &context)
                    {
                        return r;
                    }
                )*
                Err($crate::err("unknown_wrap", format!("`{tool}` carries no other calls")))
            }
        }

        // Only a component exports symbols, so several packages can link
        // into one native binary (a harness, a backend test).
        #[cfg(target_arch = "wasm32")]
        $crate::bindings::export!(AomiPackage with_types_in $crate::bindings);

        // The SDK version, read into the release's provenance.
        const _: () = {
            #[cfg_attr(target_family = "wasm", unsafe(link_section = "aomi-sdk"))]
            #[used]
            static AOMI_SDK_VERSION: [u8; $crate::__private::SDK_MARK.len()] =
                $crate::__private::SDK_MARK;
        };
    };
}
