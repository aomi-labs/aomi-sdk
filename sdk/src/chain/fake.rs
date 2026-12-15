//! Queued chain reads for native tests (public as [`crate::testing::chain`]):
//! each read must match the next expectation exactly (chain, view, method,
//! params) and takes its reply. Used when no fixture mock is installed.

use std::cell::RefCell;
use std::collections::VecDeque;

use serde_json::Value;

use super::View;
use crate::Error;
use crate::bindings::aomi::package::chain::ReadReply;
use crate::bindings::aomi::package::types::HostError;

struct Expect {
    target: String,
    method: String,
    params: Value,
    reply: Result<Value, Error>,
}

thread_local! {
    static EXPECTED: RefCell<VecDeque<Expect>> = const { RefCell::new(VecDeque::new()) };
}

/// Expects one `evm-read` and answers it with a JSON-RPC result, or with a
/// host error (`err("view_unsupported", ..)`) the package receives.
pub fn evm(chain_id: u64, view: View, method: &str, params: Value, reply: Result<Value, Error>) {
    push(format!("evm {chain_id} {view:?}"), method, params, reply);
}

/// Expects one `svm-read` and answers it.
pub fn svm(cluster: &str, method: &str, params: Value, reply: Value) {
    push(format!("svm {cluster}"), method, params, Ok(reply));
}

/// Panics if an expected read never happened, and clears the queue.
pub fn done() {
    let left = EXPECTED.with(|e| std::mem::take(&mut *e.borrow_mut()));
    assert!(left.is_empty(), "{} reads not made", left.len());
}

fn push(target: String, method: &str, params: Value, reply: Result<Value, Error>) {
    EXPECTED.with(|e| {
        e.borrow_mut().push_back(Expect {
            target,
            method: method.into(),
            params,
            reply,
        })
    });
}

fn answer(target: String, method: &str, params: &str) -> Result<ReadReply, HostError> {
    let next = EXPECTED
        .with(|e| e.borrow_mut().pop_front())
        .unwrap_or_else(|| panic!("unexpected read {target} {method} {params}"));
    let params: Value = serde_json::from_str(params).expect("params are JSON");
    assert_eq!(
        (target.as_str(), method, &params),
        (next.target.as_str(), next.method.as_str(), &next.params)
    );
    match next.reply {
        Ok(result) => Ok(ReadReply {
            result: result.to_string(),
            at: None,
        }),
        Err(e) => Err(HostError {
            code: e.code,
            message: e.message,
        }),
    }
}

pub(crate) fn evm_read(
    chain_id: u64,
    view: &View,
    method: &str,
    params: &str,
) -> Result<ReadReply, HostError> {
    answer(format!("evm {chain_id} {view:?}"), method, params)
}

pub(crate) fn svm_read(cluster: &str, method: &str, params: &str) -> Result<ReadReply, HostError> {
    answer(format!("svm {cluster}"), method, params)
}
