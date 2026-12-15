//! Native tests of tools.
//!
//! A package crate compiles natively, so `cargo test` can run its tools. Off
//! the sandbox the host imports (`http`, `chain`, `simulation`, `secrets`,
//! `log`) are served by a mock host on the test's thread:
//!
//! - With feature `testing`, a fixture file (the format in
//!   [`crate::fixture`], the same file `aomi build test` runs in the real
//!   sandbox) drives a whole call. One line per case:
//!
//!   ```rust,ignore
//!   #[test]
//!   fn swap_ready() {
//!       aomi_sdk::testing::run_fixture!("fixtures/swap-ready.json");
//!   }
//!
//!   #[test]
//!   fn every_fixture() {
//!       aomi_sdk::testing::run_fixtures!("fixtures");
//!   }
//!   ```
//!
//!   The mock enforces what the sandbox enforces per call: the host
//!   allowlist (minus the case's `unlisted`), secret injection into headers
//!   and queries, the `aomi-record` reply numbers, refused redirects, the
//!   declared transaction families and signatures, chain scope and allowed read methods, simulation senders, and the
//!   request, read and simulation limits. Strict like the sandbox runner: an
//!   unmatched request or read and an unused reply both fail the case.
//!   Pacing, the timeout and the memory cap are not emulated.
//! - Without a fixture, [`chain`] queues expected chain reads in order.
//!
//! Any other host import called natively with no mock in place panics.

use crate::Ctx;
use crate::http::{HeaderMap, Response};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod host;
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
mod mock;

pub use crate::bindings::aomi::package::chain::ReadReply;
pub use crate::bindings::aomi::package::types::HostError;
#[cfg(not(target_arch = "wasm32"))]
pub use host::{ChainHost, with_chain_host};
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
pub use mock::{Case, run_dir};

/// Queued chain reads for native tests without a fixture file: each read must
/// match the next expectation exactly (chain or cluster, view, method,
/// params) and takes its reply.
///
/// ```rust,ignore
/// use aomi_sdk::{chain::{self, View}, testing};
/// testing::chain::evm(8453, View::Latest, "eth_blockNumber", json!([]), Ok(json!("0x10")));
/// assert_eq!(testing::ready(chain::evm(8453).block_number()).unwrap(), json!("0x10"));
/// testing::chain::done();
/// ```
#[cfg(not(target_arch = "wasm32"))]
pub mod chain {
    pub use crate::chain::fake::{done, evm, svm};
}

/// A call context with fixed ids, no wallets, no chains and no continuation.
/// Set fields on it for the case under test.
pub fn ctx() -> Ctx {
    Ctx {
        call_id: "test-call".into(),
        thread_id: "test-thread".into(),
        account_id: None,
        agent_id: "test/agent".into(),
        wallets: Vec::new(),
        chains: Vec::new(),
        public: false,
        continuation: None,
    }
}

/// An HTTP reply as the host would return it, for testing code that decodes
/// one. Header names and values must be valid.
pub fn reply(status: u16, headers: &[(&str, &str)], body: impl Into<Vec<u8>>) -> Response {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        map.append(
            wstd::http::HeaderName::from_bytes(name.as_bytes()).expect("header name"),
            value.parse().expect("header value"),
        );
    }
    Response {
        status,
        headers: map,
        body: body.into(),
    }
}

/// Polls a future once: under a mock host every host call resolves without
/// yielding. Panics if the future is still pending.
#[cfg(not(target_arch = "wasm32"))]
pub fn ready<T>(f: impl std::future::IntoFuture<Output = T>) -> T {
    use std::task::{Context, Poll, Waker};
    match std::pin::pin!(f.into_future()).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("a host call yielded"),
    }
}

/// Runs a future to completion on this thread (what `package!` uses natively).
#[cfg(not(target_arch = "wasm32"))]
pub fn block_on<F: std::future::IntoFuture>(f: F) -> F::Output {
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};

    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f.into_future());
    loop {
        match f.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// Runs the fixture file at `path` (relative to the package crate) natively
/// through the crate's `package!` and panics with the reason unless the
/// outcome and every request, read and simulation are exactly as recorded.
/// Feature `testing`; call it inside a `#[test]` of the package crate.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[doc(hidden)]
#[macro_export]
// `crate::AomiPackage` is the calling package's `package!` type, on purpose.
#[allow(clippy::crate_in_macro_def)]
macro_rules! __run_fixture {
    ($path:expr $(,)?) => {
        $crate::testing::Case::load(::core::env!("CARGO_MANIFEST_DIR"), $path)
            .and_then(|case| case.run::<crate::AomiPackage>())
            .unwrap_or_else(|e| ::core::panic!("{}: {}", $path, e))
    };
}

/// Runs every `*.json` fixture in `dir` (relative to the package crate) as
/// [`run_fixture!`] does and panics listing each case that fails.
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[doc(hidden)]
#[macro_export]
#[allow(clippy::crate_in_macro_def)]
macro_rules! __run_fixtures {
    ($dir:expr $(,)?) => {
        $crate::testing::run_dir::<crate::AomiPackage>(::core::env!("CARGO_MANIFEST_DIR"), $dir)
            .unwrap_or_else(|e| ::core::panic!("{}", e))
    };
}

#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
#[doc(inline)]
pub use crate::{__run_fixture as run_fixture, __run_fixtures as run_fixtures};
