//! Native stand-ins for the host imports. Off `wasm32` the SDK's modules call
//! these instead of the WIT imports (which cannot run natively). Each goes to
//! the mock host installed on this thread; with none, chain reads fall back to
//! the queued [`crate::chain::fake`] and anything else panics.

use std::cell::RefCell;
use std::rc::Rc;

use crate::bindings::aomi::package::chain::{ReadReply, View};
use crate::bindings::aomi::package::log::Level;
use crate::bindings::aomi::package::simulation::{SimRequest, SimResult};
use crate::bindings::aomi::package::types::HostError;
use crate::http::Response;
use crate::{Error, chain::fake};

/// One outbound request as the guest built it.
#[derive(Debug)]
#[cfg_attr(not(feature = "testing"), allow(dead_code))]
pub(crate) struct Outbound {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// What a native mock answers. Single-threaded: a call runs on one thread.
pub(crate) trait Host {
    fn evm_read(
        &self,
        chain_id: u64,
        view: &View,
        method: &str,
        params: &str,
    ) -> Result<ReadReply, HostError>;
    fn svm_read(&self, cluster: &str, method: &str, params: &str) -> Result<ReadReply, HostError>;
    fn simulate(&self, request: &SimRequest) -> Result<SimResult, HostError>;
    fn has_secret(&self, slot: &str) -> bool;
    fn hmac_sha256(&self, slot: &str, message: &[u8]) -> Result<Vec<u8>, HostError>;
    fn reveal(&self, slot: &str) -> Result<String, HostError>;
    fn http(&self, request: Outbound) -> Result<Response, Error>;
    fn log(&self, level: Level, message: &str);
    fn managed_wallet(
        &self,
        reason: crate::Purpose,
        network: &str,
        account: Option<String>,
        options: String,
    ) -> Result<Option<crate::Binding>, HostError>;
    fn service_request(&self, command: &str) -> Result<String, HostError>;
    fn signed_transaction(&self) -> Result<Option<String>, HostError>;
    fn trace(&self, summary: &crate::bindings::aomi::package::trace::Summary);
}

thread_local! {
    static HOST: RefCell<Option<Rc<dyn Host>>> = const { RefCell::new(None) };
}

/// Puts back the host that was installed before, also on unwind.
struct Restore(Option<Rc<dyn Host>>);

impl Drop for Restore {
    fn drop(&mut self) {
        let previous = self.0.take();
        HOST.with(|h| *h.borrow_mut() = previous);
    }
}

/// Runs `f` with `host` serving this thread's host calls.
pub(crate) fn with_host<T>(host: Rc<dyn Host>, f: impl FnOnce() -> T) -> T {
    let _restore = Restore(HOST.with(|h| h.borrow_mut().replace(host)));
    f()
}

fn current() -> Option<Rc<dyn Host>> {
    HOST.with(|h| h.borrow().clone())
}

fn installed(import: &str) -> Rc<dyn Host> {
    current().unwrap_or_else(|| {
        panic!(
            "host import `{import}` called outside the sandbox: run the tool through a fixture \
             (aomi_sdk::testing::run_fixture!, feature `testing`)"
        )
    })
}

pub(crate) fn evm_read(
    chain_id: u64,
    view: &View,
    method: &str,
    params: &str,
) -> Result<ReadReply, HostError> {
    match current() {
        Some(host) => host.evm_read(chain_id, view, method, params),
        None => fake::evm_read(chain_id, view, method, params),
    }
}

/// A native chain for running readers and tools outside the sandbox (a
/// backend's own tests, a harness): answers `evm-read`, and a managed
/// service's `managed-wallet.request` when it implements that.
/// Every other host import panics under it.
pub trait ChainHost {
    fn evm_read(
        &self,
        chain_id: u64,
        view: &View,
        method: &str,
        params: &str,
    ) -> Result<ReadReply, HostError>;
    fn service_request(&self, _command: &str) -> Result<String, HostError> {
        panic!("service request under a ChainHost")
    }
}

struct Chain(Rc<dyn ChainHost>);

impl Host for Chain {
    fn evm_read(
        &self,
        chain_id: u64,
        view: &View,
        method: &str,
        params: &str,
    ) -> Result<ReadReply, HostError> {
        self.0.evm_read(chain_id, view, method, params)
    }
    fn svm_read(&self, _: &str, _: &str, _: &str) -> Result<ReadReply, HostError> {
        panic!("svm-read under a ChainHost")
    }
    fn simulate(&self, _: &SimRequest) -> Result<SimResult, HostError> {
        panic!("simulation under a ChainHost")
    }
    fn has_secret(&self, _: &str) -> bool {
        false
    }
    fn hmac_sha256(&self, _: &str, _: &[u8]) -> Result<Vec<u8>, HostError> {
        panic!("secrets under a ChainHost")
    }
    fn reveal(&self, _: &str) -> Result<String, HostError> {
        panic!("secrets under a ChainHost")
    }
    fn http(&self, _: Outbound) -> Result<Response, Error> {
        panic!("HTTP under a ChainHost")
    }
    fn log(&self, level: Level, message: &str) {
        eprintln!("[{level:?}] {message}");
    }
    fn managed_wallet(
        &self,
        _: crate::Purpose,
        _: &str,
        _: Option<String>,
        _: String,
    ) -> Result<Option<crate::Binding>, HostError> {
        panic!("managed wallet under a ChainHost")
    }
    fn service_request(&self, command: &str) -> Result<String, HostError> {
        self.0.service_request(command)
    }
    fn signed_transaction(&self) -> Result<Option<String>, HostError> {
        Ok(None)
    }
    fn trace(&self, _: &crate::bindings::aomi::package::trace::Summary) {}
}

/// Runs `f` with `host` answering this thread's chain reads.
pub fn with_chain_host<T>(host: Rc<dyn ChainHost>, f: impl FnOnce() -> T) -> T {
    with_host(Rc::new(Chain(host)), f)
}

pub(crate) fn svm_read(cluster: &str, method: &str, params: &str) -> Result<ReadReply, HostError> {
    match current() {
        Some(host) => host.svm_read(cluster, method, params),
        None => fake::svm_read(cluster, method, params),
    }
}

pub(crate) fn simulate(request: &SimRequest) -> Result<SimResult, HostError> {
    installed("simulation.run").simulate(request)
}

pub(crate) fn has_secret(slot: &str) -> bool {
    installed("secrets.has").has_secret(slot)
}

pub(crate) fn hmac_sha256(slot: &str, message: &[u8]) -> Result<Vec<u8>, HostError> {
    installed("secrets.hmac-sha256").hmac_sha256(slot, message)
}

pub(crate) fn reveal(slot: &str) -> Result<String, HostError> {
    installed("secrets.reveal").reveal(slot)
}

pub(crate) fn http(request: Outbound) -> Result<Response, Error> {
    installed("wasi:http").http(request)
}

/// With no mock, a log line goes to stderr (which `cargo test` captures).
pub(crate) fn log(level: Level, message: &str) {
    match current() {
        Some(host) => host.log(level, message),
        None => eprintln!("[{level:?}] {message}"),
    }
}

pub(crate) fn managed_wallet(
    reason: crate::Purpose,
    network: &str,
    account: Option<&str>,
    options: &str,
) -> Result<Option<crate::Binding>, HostError> {
    installed("managed-wallet.resolve").managed_wallet(
        reason,
        network,
        account.map(str::to_owned),
        options.into(),
    )
}

pub(crate) fn service_request(command: &str) -> Result<String, HostError> {
    installed("managed-wallet.request").service_request(command)
}

pub(crate) fn signed_transaction() -> Result<Option<String>, HostError> {
    installed("continuation.signed-transaction").signed_transaction()
}

/// With no mock, a trace summary is dropped.
pub(crate) fn trace(summary: &crate::bindings::aomi::package::trace::Summary) {
    if let Some(host) = current() {
        host.trace(summary);
    }
}
