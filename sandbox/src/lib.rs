//! Runs Aomi packages: WASM components built against `aomi:package@2.6.0`
//! (`wit/package.wit`). Each call gets a fresh pooled instance with the contract's
//! limits; every import of the world is linked here, and the backend supplies
//! secret values, chain reads and simulations through [`HostServices`].
//!
//! Without the default `runtime` feature the crate holds only the `aomi.toml`
//! config types, the limits and the error codes.

mod capabilities;
mod config;
mod error;
// Only the runtime matches requests; the rules alone are parsed everywhere.
#[cfg_attr(not(feature = "runtime"), allow(dead_code))]
mod grant;
#[cfg(feature = "runtime")]
pub mod guard;
#[cfg(feature = "runtime")]
mod host;
#[cfg(feature = "runtime")]
mod http;
mod limits;
#[cfg(feature = "runtime")]
mod sandbox;
pub mod trace;
pub mod yaml;

pub use capabilities::RequestedSignature;
pub use config::{
    Capabilities, Family, InitialWalletMode, LimitsConfig, Network, Pace, PackageConfig,
    PackageInfo, Rate, SecretEncoding, SecretOwner, SecretSlot, SignatureCapability,
    SignatureDomain, SignatureKind, ToolConfig, WalletPolicy, permission_sections,
};
pub use error::{Error, ErrorCode};
pub use grant::{AsOf, FieldRule, GrantField, GrantMethod, HttpGrant};

/// The `aomi:package` major this host runs: `contract` in the manifest a
/// component's `describe()` returns.
pub const WORLD: u32 = 2;

/// The newest `aomi:package` version of each major this host links. A 2.0
/// is added beside 1.x, never in place of it (sdk/wit/CONTRACT.md §15). A
/// package's `[package] engine` must admit one of them, and every
/// `aomi:package` interface its component imports must be served: the same
/// major, at or below the served version.
pub const SERVED: &[&str] = &["2.6.0"];

#[cfg(feature = "runtime")]
pub use http::HttpRecord;
pub use limits::Limits;
#[cfg(feature = "runtime")]
pub use sandbox::{
    CallOutput, PackageModule, PositionFact, ReadError, ReadOutput, Sandbox, VenueFacts,
};

#[cfg(feature = "runtime")]
pub use bindings::aomi::package::chain::{ReadReply, View};
#[cfg(feature = "runtime")]
pub use bindings::aomi::package::facts::{Depth, Fact};
#[cfg(feature = "runtime")]
pub use bindings::aomi::package::managed_wallet::{Binding, BindingStatus, Purpose};
#[cfg(feature = "runtime")]
pub use bindings::aomi::package::quotes::{PerpQuote, Quote, RangeState};
#[cfg(feature = "runtime")]
pub use bindings::aomi::package::simulation::{SimRequest, SimResult};
#[cfg(feature = "runtime")]
pub use bindings::aomi::package::types::{
    CallContext, Chain, Item, Leg, LegRole, Manifest, NftId, Outcome, Position, PositionKind,
    ReadContext, TickRange, ToolError,
};
#[cfg(feature = "runtime")]
pub use bindings::aomi::package::venue::{
    Account as VenueAccount, Holding as VenueHolding, Instrument, Side,
};

/// Host bindings for the `%package` world.
#[cfg(feature = "runtime")]
pub mod bindings {
    wasmtime::component::bindgen!({
        path: "wit",
        world: "%package",
        imports: { default: async },
        exports: { default: async },
        with: {
            "wasi:http": wasmtime_wasi_http::p2::bindings::http,
            "wasi:io": wasmtime_wasi::p2::bindings::io,
            "wasi:clocks": wasmtime_wasi::p2::bindings::clocks,
            "wasi:random": wasmtime_wasi::p2::bindings::random,
            "wasi:cli": wasmtime_wasi::p2::bindings::cli,
        },
    });
}

/// What the backend provides to a call. One value per call, so it can carry the
/// call's thread and wallet scope (for `staged` views and simulation prefixes).
/// An `Err` reaches the package as is: `chain_read_failed` for a backend
/// failure, or the §5 refusal (`view_unsupported`, `chain_not_allowed`) the
/// backend's own checks reached.
#[cfg(feature = "runtime")]
#[async_trait::async_trait]
pub trait HostServices: Send + Sync {
    /// How much a position read should answer.
    fn depth(&self) -> Depth {
        Depth::Position
    }

    /// Only the host's isolated service invocation implements this import.
    async fn service_request(&self, _command: &str) -> Result<String, Error> {
        Err(Error::new(ErrorCode::SignNotDeclared, "no service context"))
    }

    /// Resolve a public binding for this exact package call.
    async fn managed_wallet(
        &self,
        _reason: Purpose,
        _network: &str,
        _account: Option<String>,
        _options: String,
    ) -> Result<Option<Binding>, Error> {
        Err(Error::new(
            ErrorCode::SignNotDeclared,
            "managed wallet unavailable",
        ))
    }

    /// The slot's value, or `None` when it has none. Asked lazily, at most once
    /// per slot per call.
    async fn secret(
        &self,
        package: &str,
        slot: &str,
        owner: SecretOwner,
        account_id: Option<&str>,
    ) -> Option<String>;

    /// One allowlisted EVM read, after the sandbox's checks.
    async fn evm_read(
        &self,
        chain_id: u64,
        view: &View,
        method: &str,
        params: &serde_json::Value,
    ) -> Result<ReadReply, Error>;

    /// One allowlisted Solana read at latest state.
    async fn svm_read(
        &self,
        cluster: &str,
        method: &str,
        params: &serde_json::Value,
    ) -> Result<ReadReply, Error>;

    /// One stateless simulation, after the sandbox's checks.
    async fn simulate(&self, request: &SimRequest) -> Result<SimResult, Error>;

    /// The signed transaction payload (base64 for SVM, 0x hex for EVM) of the
    /// call's resolved venue-broadcast commit when it is awaiting broadcast.
    async fn continuation_signed_transaction(&self) -> Result<Option<String>, Error> {
        Ok(None)
    }
}
