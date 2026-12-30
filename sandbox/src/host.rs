//! The world's own imports: `secrets`, `chain`, `simulation`, `log` and `trace`.
//! Checks run here; values, reads and simulations come from [`crate::HostServices`].

use std::collections::HashMap;

use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::Sha256;

use crate::bindings::aomi::package::types::{ChainFamily, HostError};
use crate::bindings::aomi::package::{chain, continuation, log, secrets, simulation, trace, venue};
use crate::sandbox::{Call, CallState, Entry};
use crate::{
    Chain, Error, ErrorCode, ReadReply, SecretEncoding, SecretOwner, SimRequest, SimResult, View,
};

const HMAC_MESSAGE_CAP: usize = 64 * 1024;
const READ_REPLY_CAP: usize = 1024 * 1024;
const SIM_CALLS_CAP: usize = 16;
const SIM_READS_CAP: usize = 16;
const LOG_LINES: u32 = 64;
const LOG_LINE_BYTES: usize = 1024;

impl crate::bindings::aomi::package::quotes::Host for CallState {
    async fn set(&mut self, contract: String, id: String, value: crate::Quote) -> bool {
        let Some(quotes) = &mut self.quotes else {
            return false;
        };
        set_once(quotes, contract, id, value)
    }
}

const VENUE_FACTS: usize = 1024;

/// Keeps one fact per (contract, position id).
fn set_once<T>(
    facts: &mut HashMap<(String, String), T>,
    contract: String,
    id: String,
    value: T,
) -> bool {
    let named = !contract.is_empty() && !id.is_empty() && contract.len() <= 128 && id.len() <= 256;
    let key = (contract, id);
    let free = named && facts.len() < VENUE_FACTS && !facts.contains_key(&key);
    if free {
        facts.insert(key, value);
    }
    free
}

/// A venue's own name for something: short, printable and trimmed.
fn name(text: &str) -> bool {
    !text.is_empty() && text.len() <= 128 && text == text.trim() && !text.contains(char::is_control)
}

/// An exact decimal: digits, at most one point between digits, and a sign
/// where one is allowed.
fn decimal(text: &str, signed: bool) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let text = match text.strip_prefix('-') {
        Some(rest) if signed => rest,
        Some(_) => return false,
        None => text,
    };
    text.len() <= 96
        && match text.split_once('.') {
            Some((whole, frac)) => digits(whole) && digits(frac),
            None => digits(text),
        }
}

impl crate::Fact {
    fn sound(&self) -> bool {
        use crate::Fact as F;
        let raw = |text: &str| decimal(text, false) && !text.contains('.');
        match self {
            F::Rate(r) => name(&r.asset) && decimal(&r.yearly, true),
            F::Size(a) | F::Available(a) => name(&a.asset) && raw(&a.raw),
            F::Backing(b) => name(&b.asset) && decimal(&b.share, false),
            F::Share(worth) => raw(worth),
            F::Fee(fee) => decimal(fee, false),
            F::Manager(who) => name(who),
            F::PoolFee(_) | F::Asked(_) => true,
        }
    }
}

impl crate::bindings::aomi::package::facts::Host for CallState {
    async fn wanted(&mut self) -> crate::Depth {
        self.call.services.depth()
    }

    async fn set(&mut self, contract: String, id: Option<String>, fact: crate::Fact) -> bool {
        let Some(facts) = &mut self.facts else {
            return false;
        };
        let named = name(&contract)
            && id
                .as_ref()
                .is_none_or(|id| !id.is_empty() && id.len() <= 256);
        let sound = named && facts.len() < VENUE_FACTS && fact.sound();
        if sound {
            facts.push(crate::PositionFact { contract, id, fact });
        }
        sound
    }
}

impl venue::Holding {
    fn sound(&self) -> bool {
        let i = &self.instrument;
        let unsigned = [
            &self.entry,
            &self.mark,
            &self.liquidation,
            &self.leverage,
            &self.margin,
        ];
        [&i.venue, &i.symbol, &i.settlement, &self.account]
            .into_iter()
            .all(|text| name(text))
            && decimal(&self.size, false)
            && (unsigned.into_iter().flatten()).all(|text| decimal(text, false))
            && self.unrealized_pnl.iter().all(|text| decimal(text, true))
    }
}

impl venue::Host for CallState {
    async fn hold(&mut self, value: venue::Holding) -> bool {
        let Some(facts) = &mut self.venue else {
            return false;
        };
        let sound = facts.len() < VENUE_FACTS && value.sound();
        if sound {
            facts.holdings.push(value);
        }
        sound
    }

    async fn hold_position(&mut self, contract: String, id: String, value: venue::Holding) -> bool {
        match &mut self.perps {
            Some(perps) => value.sound() && set_once(perps, contract, id, value),
            None => false,
        }
    }

    async fn report(&mut self, value: venue::Account) -> bool {
        let Some(facts) = &mut self.venue else {
            return false;
        };
        let sound = facts.len() < VENUE_FACTS
            && [&value.venue, &value.account, &value.currency]
                .into_iter()
                .all(|text| name(text))
            && decimal(&value.equity, true)
            && value.available.iter().all(|text| decimal(text, true))
            && value.margin_used.iter().all(|text| decimal(text, false))
            && !(facts.accounts.iter()).any(|a| {
                a.venue == value.venue && a.account == value.account && a.currency == value.currency
            });
        if sound {
            facts.accounts.push(value);
        }
        sound
    }
}

#[test]
fn a_decimal_is_exact() {
    for ok in ["0", "12.50", "0.000000000000000001", "0012"] {
        assert!(decimal(ok, false), "{ok}");
    }
    assert!(decimal("-1.5", true));
    for bad in [
        "", "-1", "+1", "1e5", ".5", "5.", "1.2.3", "NaN", " 1", "1,000", "0x1",
    ] {
        assert!(!decimal(bad, false), "{bad}");
    }
}

const EVM_METHODS: [&str; 8] = [
    "eth_chainId",
    "eth_blockNumber",
    "eth_call",
    "eth_getBalance",
    "eth_getTransactionCount",
    "eth_getCode",
    "eth_getTransactionReceipt",
    "eth_getTransactionByHash",
];
/// Methods whose second parameter is a block tag.
const EVM_BLOCK_PARAM: [&str; 4] = [
    "eth_call",
    "eth_getBalance",
    "eth_getTransactionCount",
    "eth_getCode",
];
/// Methods that read by hash and cannot see a staged fork.
const EVM_NOT_STAGED: [&str; 2] = ["eth_getTransactionReceipt", "eth_getTransactionByHash"];
const SVM_METHODS: [&str; 11] = [
    "getMultipleAccounts",
    "getAccountInfo",
    "getBalance",
    "getTokenAccountsByOwner",
    "getSignaturesForAddress",
    "getTransaction",
    "getTokenLargestAccounts",
    "getTokenSupply",
    "getSlot",
    "getBlock",
    "getProgramAccounts",
];

impl Call {
    /// The slot's value for this call. `None` when the slot is undeclared, has no
    /// value, or is a person slot in a guest or public call.
    pub async fn secret(&self, name: &str) -> Option<String> {
        let slot = self.config.slot(name)?;
        if slot.owner == SecretOwner::Person && (self.ctx.account_id.is_none() || self.ctx.public) {
            return None;
        }
        let mut cache = self.secrets.lock().await;
        if let Some(value) = cache.get(name) {
            return value.clone();
        }
        let value = self
            .services
            .secret(
                &self.config.package.name,
                name,
                slot.owner,
                self.ctx.account_id.as_deref(),
            )
            .await
            .filter(|value| !value.is_empty());
        cache.insert(name.to_owned(), value.clone());
        value
    }

    fn allows(&self, chain: &Chain) -> bool {
        self.ctx
            .chains
            .iter()
            .any(|allowed| match (allowed, chain) {
                (Chain::Evm(a), Chain::Evm(b)) => a == b,
                (Chain::Svm(a), Chain::Svm(b)) => a == b,
                _ => false,
            })
    }
}

impl CallState {
    /// Hands a host error to the package. Every refusal also fails the call, except
    /// `chain_read_failed`, which is the backend's failure for the package to handle.
    fn answer<T>(&self, result: Result<T, Error>) -> Result<T, HostError> {
        result.map_err(|error| match error.code {
            ErrorCode::ChainReadFailed => error.into(),
            _ => self.call.refuse(error).into(),
        })
    }

    fn count_read(&mut self) -> Result<(), Error> {
        if self.chain_reads >= self.call.limits.chain_reads {
            return Err(Error::new(
                ErrorCode::ChainReadLimit,
                format!("more than {} chain reads", self.call.limits.chain_reads),
            ));
        }
        self.chain_reads += 1;
        (self.call.reads).store(self.chain_reads, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    async fn hmac(&mut self, name: &str, message: &[u8]) -> Result<Vec<u8>, Error> {
        let missing = |why: &str| Error::new(ErrorCode::SecretMissing, format!("{name} {why}"));
        let slot = self
            .call
            .config
            .slot(name)
            .filter(|slot| slot.hmac)
            .ok_or_else(|| missing("is not a declared hmac slot"))?;
        if message.len() > HMAC_MESSAGE_CAP {
            return Err(Error::new(
                ErrorCode::PackageTrap,
                format!("hmac message is above {HMAC_MESSAGE_CAP} bytes"),
            ));
        }
        let value = self
            .call
            .secret(name)
            .await
            .ok_or_else(|| missing("has no value"))?;
        let key = match slot.encoding {
            SecretEncoding::Utf8 => value.into_bytes(),
            SecretEncoding::Base64 => base64::engine::general_purpose::STANDARD
                .decode(value)
                .map_err(|_| missing("is not valid base64"))?,
        };
        let mut mac = Hmac::<Sha256>::new_from_slice(&key).expect("HMAC takes any key length");
        mac.update(message);
        Ok(mac.finalize().into_bytes().to_vec())
    }

    async fn reveal(&mut self, name: &str) -> Result<String, Error> {
        let slot = self.call.config.slot(name).ok_or_else(|| {
            Error::new(
                ErrorCode::SecretMissing,
                format!("{name} is not a declared slot"),
            )
        })?;
        if slot.owner != SecretOwner::Builder || !slot.reveal {
            return Err(Error::new(
                ErrorCode::SecretNotRevealable,
                format!("{name} is not a builder slot with reveal = true"),
            ));
        }
        let value =
            self.call.secret(name).await.ok_or_else(|| {
                Error::new(ErrorCode::SecretMissing, format!("{name} has no value"))
            })?;
        self.call.reveal(&value);
        Ok(value)
    }

    async fn evm_read(
        &mut self,
        chain_id: u64,
        view: View,
        method: &str,
        params: &str,
    ) -> Result<ReadReply, Error> {
        if !EVM_METHODS.contains(&method) {
            return Err(Error::new(
                ErrorCode::ChainMethodNotAllowed,
                format!("{method} is not an allowed EVM read"),
            ));
        }
        if !self.call.allows(&Chain::Evm(chain_id)) {
            return Err(Error::new(
                ErrorCode::ChainNotAllowed,
                format!("chain {chain_id} is not one of this agent's chains"),
            ));
        }
        // A reader pinned to a block reads there, whatever view it asked for;
        // another block or a staged view would answer for a different block.
        let view = match (self.call.block, view) {
            (None, view) => view,
            (Some(pin), View::Latest) => View::Block(pin),
            (Some(pin), View::Block(at)) if at == pin => View::Block(pin),
            (Some(pin), _) => {
                return Err(Error::new(
                    ErrorCode::ViewUnsupported,
                    format!("this read is pinned to block {pin}; read latest or block {pin}"),
                ));
            }
        };
        if matches!(view, View::Staged(_)) && EVM_NOT_STAGED.contains(&method) {
            return Err(Error::new(
                ErrorCode::ViewUnsupported,
                format!("{method} cannot read a staged view"),
            ));
        }
        let params = Self::params(params)?;
        if EVM_BLOCK_PARAM.contains(&method) && params.get(1).is_some_and(|tag| tag != "latest") {
            return Err(Error::new(
                ErrorCode::ViewUnsupported,
                format!("{method}: the view picks the block; pass \"latest\" or nothing"),
            ));
        }
        self.count_read()?;
        let reply = self
            .call
            .services
            .evm_read(chain_id, &view, method, &params)
            .await?;
        Self::capped(reply)
    }

    async fn svm_read(
        &mut self,
        cluster: String,
        method: &str,
        params: &str,
    ) -> Result<ReadReply, Error> {
        if !SVM_METHODS.contains(&method) {
            return Err(Error::new(
                ErrorCode::ChainMethodNotAllowed,
                format!("{method} is not an allowed Solana read"),
            ));
        }
        if !self.call.allows(&Chain::Svm(cluster.clone())) {
            return Err(Error::new(
                ErrorCode::ChainNotAllowed,
                format!("cluster {cluster} is not one of this agent's chains"),
            ));
        }
        if let Some(pin) = self.call.block {
            return Err(Error::new(
                ErrorCode::ViewUnsupported,
                format!("this read is pinned to block {pin}; a Solana read cannot be pinned"),
            ));
        }
        let params = Self::params(params)?;
        self.count_read()?;
        let reply = self
            .call
            .services
            .svm_read(&cluster, method, &params)
            .await?;
        Self::capped(reply)
    }

    async fn simulate(&mut self, request: SimRequest) -> Result<SimResult, Error> {
        if !self.call.allows(&Chain::Evm(request.chain_id)) {
            return Err(Error::new(
                ErrorCode::ChainNotAllowed,
                format!(
                    "chain {} is not one of this agent's chains",
                    request.chain_id
                ),
            ));
        }
        let in_scope = self.call.ctx.wallets.iter().any(|wallet| {
            matches!(wallet.family, ChainFamily::Evm)
                && wallet.address.eq_ignore_ascii_case(&request.from)
        });
        if !in_scope {
            return Err(Error::new(
                ErrorCode::ChainNotAllowed,
                format!("sender {} is not an EVM wallet in scope", request.from),
            ));
        }
        if request.calls.len() > SIM_CALLS_CAP || request.reads.len() > SIM_READS_CAP {
            return Err(Error::new(
                ErrorCode::ChainReadLimit,
                format!(
                    "a simulation takes at most {SIM_CALLS_CAP} calls and {SIM_READS_CAP} reads"
                ),
            ));
        }
        if self.simulations >= self.call.limits.simulations {
            return Err(Error::new(
                ErrorCode::ChainReadLimit,
                format!("more than {} simulations", self.call.limits.simulations),
            ));
        }
        self.simulations += 1;
        self.call.services.simulate(&request).await
    }

    /// JSON-RPC params: a JSON array.
    fn params(params: &str) -> Result<Value, Error> {
        match serde_json::from_str(params) {
            Ok(params @ Value::Array(_)) => Ok(params),
            _ => Err(Error::new(
                ErrorCode::ChainReadFailed,
                "params must be a JSON array",
            )),
        }
    }

    fn capped(reply: ReadReply) -> Result<ReadReply, Error> {
        if reply.result.len() > READ_REPLY_CAP {
            return Err(Error::new(
                ErrorCode::ChainReadLimit,
                format!("the reply is above {READ_REPLY_CAP} bytes"),
            ));
        }
        Ok(reply)
    }
}

impl secrets::Host for CallState {
    async fn has(&mut self, slot: String) -> bool {
        self.call.secret(&slot).await.is_some()
    }

    async fn hmac_sha256(&mut self, slot: String, message: Vec<u8>) -> Result<Vec<u8>, HostError> {
        let result = self.hmac(&slot, &message).await;
        self.answer(result)
    }

    async fn reveal(&mut self, slot: String) -> Result<String, HostError> {
        let result = CallState::reveal(self, &slot).await;
        self.answer(result)
    }
}

impl chain::Host for CallState {
    async fn evm_read(
        &mut self,
        chain_id: u64,
        at: View,
        method: String,
        params: String,
    ) -> Result<ReadReply, HostError> {
        let result = CallState::evm_read(self, chain_id, at, &method, &params).await;
        self.answer(result)
    }

    async fn svm_read(
        &mut self,
        cluster: String,
        method: String,
        params: String,
    ) -> Result<ReadReply, HostError> {
        let result = CallState::svm_read(self, cluster, &method, &params).await;
        self.answer(result)
    }
}

impl simulation::Host for CallState {
    async fn run(&mut self, request: SimRequest) -> Result<SimResult, HostError> {
        let result = self.simulate(request).await;
        self.answer(result)
    }
}

impl log::Host for CallState {
    async fn emit(&mut self, level: log::Level, message: String) {
        if self.log_lines >= LOG_LINES {
            return;
        }
        self.log_lines += 1;
        let mut line = self.call.redact(&message);
        line.truncate(line.floor_char_boundary(LOG_LINE_BYTES));
        let package = self.call.config.package.name.as_str();
        let release = self.call.digest.as_str();
        let call_id = self.call.ctx.call_id.as_str();
        match level {
            log::Level::Debug => tracing::debug!(package, release, call_id, "{line}"),
            log::Level::Info => tracing::info!(package, release, call_id, "{line}"),
            log::Level::Warn => tracing::warn!(package, release, call_id, "{line}"),
            log::Level::Error => tracing::error!(package, release, call_id, "{line}"),
        }
    }
}

impl crate::bindings::aomi::package::managed_wallet::Host for CallState {
    async fn request(&mut self, command: String) -> Result<String, HostError> {
        let result = if self.call.entry != Entry::Service
            || self.call.config.wallet.is_none()
            || command.len() > 128 * 1024
        {
            Err(Error::new(
                ErrorCode::SignNotDeclared,
                "service request denied",
            ))
        } else {
            self.call.services.service_request(&command).await
        };
        self.answer(result)
    }

    async fn resolve(
        &mut self,
        reason: crate::Purpose,
        network: String,
        account: Option<String>,
        options: String,
    ) -> Result<Option<crate::Binding>, HostError> {
        let result = if self.call.config.wallet.is_none() {
            Err(Error::new(ErrorCode::SignNotDeclared, "no wallet declared"))
        } else if !matches!(self.call.entry, Entry::Tool | Entry::Service) {
            Err(Error::new(
                ErrorCode::SignNotDeclared,
                "a reader has no managed wallet",
            ))
        } else {
            self.call
                .services
                .managed_wallet(reason, &network, account, options)
                .await
        };
        self.answer(result)
    }
}

impl continuation::Host for CallState {
    async fn signed_transaction(&mut self) -> Result<Option<String>, HostError> {
        let result = if self.call.ctx.continuation.is_none() {
            Err(Error::new(
                ErrorCode::ContinuationInvalid,
                "this call has no continuation",
            ))
        } else {
            self.call.services.continuation_signed_transaction().await
        };
        self.answer(result)
    }
}

impl trace::Host for CallState {
    /// Keeps the summary as set; the call bounds and redacts it when it returns, once every
    /// secret it touches is known.
    async fn set(&mut self, summary: trace::Summary) {
        *self.call.trace.lock().unwrap() = Some(summary.into());
    }
}

impl From<trace::Summary> for crate::trace::Summary {
    fn from(s: trace::Summary) -> Self {
        use crate::trace::{
            AddressTag, CountTag, Detail, MarketTag, Quoted, State, Tag, TextTag, TokenRef,
        };
        let token = |t: trace::TokenRef| TokenRef {
            chain: t.chain,
            query: t.query,
        };
        let tag = |tag| match tag {
            trace::Tag::Chain(chain) => Tag::Chain(chain),
            trace::Tag::Token(t) => Tag::Token(token(t)),
            trace::Tag::Quoted(q) => Tag::Quoted(Quoted {
                token: token(q.token),
                amount: q.amount,
                reported: q.reported,
            }),
            trace::Tag::Text(t) => Tag::Text(TextTag {
                glyph: t.glyph,
                text: t.text,
            }),
            trace::Tag::Market(m) => Tag::Market(MarketTag {
                name: m.name,
                side: m.side,
                size: m.size,
            }),
            trace::Tag::Count(c) => Tag::Count(CountTag {
                n: c.n,
                noun: c.noun,
            }),
            trace::Tag::Address(a) => Tag::Address(AddressTag {
                chain: a.chain,
                address: a.address,
            }),
            trace::Tag::Status(state) => Tag::Status(match state {
                trace::State::Pending => State::Pending,
                trace::State::Open => State::Open,
                trace::State::Partial => State::Partial,
                trace::State::Filled => State::Filled,
                trace::State::Delivered => State::Delivered,
                trace::State::Canceled => State::Canceled,
                trace::State::Failed => State::Failed,
                trace::State::Sandbox => State::Sandbox,
            }),
        };
        Self {
            glyph: s.glyph,
            tags: s.tags.into_iter().map(tag).collect(),
            details: (s.details.into_iter())
                .map(|d| Detail {
                    label: d.label,
                    value: d.value,
                })
                .collect(),
        }
    }
}
