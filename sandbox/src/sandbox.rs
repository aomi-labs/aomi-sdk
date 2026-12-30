use std::collections::HashMap;
#[cfg(feature = "test-resolve")]
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};
use wasmtime::component::{Component, HasSelf, Linker, ResourceTable};
use wasmtime::{
    Cache, CacheConfig, Config, Engine, InstanceAllocationStrategy, PoolingAllocationConfig,
    ResourceLimiter, Store, StoreLimits, StoreLimitsBuilder,
};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};
use wasmtime_wasi_http::{WasiHttpCtx, WasiHttpCtxView, WasiHttpView};

use crate::bindings::aomi::package::types::{
    Item, Outcome, Position, PositionKind, ReadContext, SignRequest,
};
use crate::bindings::aomi::package::{chain, continuation, log, secrets, simulation, trace, venue};
use crate::bindings::{Package, PackagePre};
use crate::grant::{Holder, HttpGrant};
use crate::http::{Egress, HttpLedger, Pacer, Resolver};
use crate::{
    CallContext, Error, ErrorCode, HostServices, HttpRecord, Limits, Manifest, PackageConfig,
    ReadReply, SecretOwner, SimRequest, SimResult, ToolError, View, WORLD,
};

/// The longest exposed tool name, `<package>_<tool>`.
const NAME_LIMIT: usize = 64;
const EPOCH_TICK: Duration = Duration::from_millis(10);
/// Soft limits of the compiled-code cache on disk.
const CACHE_BYTES: u64 = 512 << 20;
const CACHE_FILES: u64 = 1_000;

/// Process-wide: the engine (pooling allocator, epoch interruption), the linker for
/// every import of the world, the epoch ticker thread and the pacing buckets.
pub struct Sandbox {
    engine: Engine,
    cache: Option<Cache>,
    linker: Linker<CallState>,
    pacer: Arc<Pacer>,
    resolve: Arc<Resolver>,
    ticker: Arc<AtomicBool>,
}

/// One compiled release: its digest, pre-linked instance, `aomi.toml` part and
/// the `describe()` manifest.
pub struct PackageModule {
    digest: String,
    /// Who the pacer charges this module's HTTP, `describe()` included.
    pace_key: String,
    pre: PackagePre<CallState>,
    config: Arc<PackageConfig>,
    limits: Limits,
    manifest: Manifest,
}

/// A call's result: the package's outcome or its own tool error, every HTTP
/// record of the call (what `prepared-tx.evidence` refers to), and the last
/// summary the package set with `trace.set` (1.2), bounded; none on an error.
#[derive(Debug)]
pub struct CallOutput {
    pub result: Result<Outcome, ToolError>,
    pub records: Vec<HttpRecord>,
    pub trace: Option<crate::trace::Summary>,
}

/// Store data of one call.
pub struct CallState {
    table: ResourceTable,
    wasi: WasiCtx,
    http: WasiHttpCtx,
    egress: Egress,
    memory: StoreLimits,
    memory_denied: bool,
    pub(crate) call: Arc<Call>,
    pub(crate) chain_reads: u32,
    pub(crate) simulations: u32,
    pub(crate) log_lines: u32,
    pub(crate) quotes: Option<Quotes>,
    pub(crate) venue: Option<VenueFacts>,
    pub(crate) perps: Option<Perps>,
    pub(crate) facts: Option<Vec<PositionFact>>,
}

/// What a read reported in a venue's own terms, in the order it was reported.
#[derive(Clone, Debug, Default)]
pub struct VenueFacts {
    pub holdings: Vec<crate::VenueHolding>,
    pub accounts: Vec<crate::VenueAccount>,
}

impl VenueFacts {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.holdings.len() + self.accounts.len()
    }
}

/// One thing a read said about the position with this contract and id. It may
/// be about one the wallet does not hold, when the host asked for more than
/// positions.
#[derive(Clone, Debug)]
pub struct PositionFact {
    pub contract: String,
    pub id: Option<String>,
    pub fact: crate::Fact,
}

type Quotes = HashMap<(String, String), crate::Quote>;
type Perps = HashMap<(String, String), crate::VenueHolding>;

/// Only attach a fact to a unique result of the right kind in this call.
fn matching<T>(
    rows: &[Position],
    mut facts: HashMap<(String, String), T>,
    fits: impl Fn(PositionKind, &T) -> bool,
) -> HashMap<(String, String), T> {
    let mut matched = std::collections::HashSet::new();
    for row in rows {
        let Some(id) = &row.id else { continue };
        let key = (row.contract.clone(), id.clone());
        let Some(fact) = facts.get(&key) else {
            continue;
        };
        if !matched.insert(key.clone()) || !fits(row.kind, fact) {
            facts.remove(&key);
        }
    }
    facts.retain(|key, _| matched.contains(key));
    facts
}

fn matching_quotes(rows: &[Position], quotes: Quotes) -> Quotes {
    matching(rows, quotes, |kind, quote| {
        matches!(
            (kind, quote),
            (PositionKind::Concentrated, crate::Quote::Range(_))
                | (PositionKind::Perp, crate::Quote::Perp(_))
        )
    })
}

#[test]
fn quotes_belong_to_one_matching_position() {
    let mut row = Position {
        id: Some("7".into()),
        kind: PositionKind::Concentrated,
        contract: "pool".into(),
        legs: vec![],
        range: None,
        health: None,
    };
    let quotes = || {
        Quotes::from([(
            ("pool".into(), "7".into()),
            crate::Quote::Range(crate::RangeState {
                current: 1,
                bin_step_bps: None,
            }),
        )])
    };
    assert_eq!(
        matching_quotes(std::slice::from_ref(&row), quotes()).len(),
        1
    );
    assert!(matching_quotes(&[row.clone(), row.clone()], quotes()).is_empty());
    assert!(matching_quotes(&[], quotes()).is_empty());
    row.kind = PositionKind::Lending;
    assert!(matching_quotes(&[row], quotes()).is_empty());
}

/// The part of a call that outlives a host function: HTTP futures run on their
/// own tasks and reach it through an `Arc`.
pub(crate) struct Call {
    pub entry: Entry,
    pub config: Arc<PackageConfig>,
    /// The pacer's key for this package (see [`PackageModule::new`]).
    pub pace_key: String,
    pub digest: String,
    pub limits: Limits,
    pub ctx: CallContext,
    pub services: Arc<dyn HostServices>,
    pub pacer: Arc<Pacer>,
    pub resolve: Arc<Resolver>,
    pub secrets: tokio::sync::Mutex<HashMap<String, Option<String>>>,
    pub ledger: Mutex<HttpLedger>,
    pub trace: Mutex<Option<crate::trace::Summary>>,
    failure: Mutex<Option<Error>>,
    redactions: Mutex<Vec<String>>,
    /// Chain reads counted so far (`evm-read-many` counts one).
    pub reads: std::sync::atomic::AtomicU32,
    /// A reader call's pinned block: every EVM read is served there.
    pub block: Option<u64>,
    /// A reader call of a package that lists what its readers may send.
    pub reader: Option<ReaderHttp>,
}

/// The export a call runs. Only a tool or the service can see a managed
/// wallet, and only the service can send requests through it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Describe,
    Tool,
    Reader,
    Service,
}

/// What one reader call may send over HTTP.
pub(crate) struct ReaderHttp {
    pub name: String,
    pub grants: Vec<HttpGrant>,
    /// The account the call reads for; `confirm` reads for none.
    pub holder: Option<Holder>,
}

/// A reader call's result and the chain reads it was counted, also when
/// it failed.
#[derive(Debug)]
pub struct ReadOutput<T> {
    pub result: Result<T, ReadError>,
    pub chain_reads: u32,
    /// Every HTTP reply this call received, also when it failed.
    pub http: Vec<HttpRecord>,
    /// A listed host could not be reached, or broke off its reply.
    pub unanswered: bool,
    /// Only returned by `read`, keyed by (contract, position id).
    pub quotes: Quotes,
    /// Only returned by `read`.
    pub venue: VenueFacts,
    /// The market behind each perp position, keyed like `quotes`.
    pub perps: Perps,
    /// Only returned by `read`, in the order they were set.
    pub facts: Vec<PositionFact>,
}

impl<T> ReadOutput<T> {
    fn finish(call: &Call, result: Result<Result<T, ToolError>, Error>) -> Self {
        let mut ledger = call.ledger.lock().unwrap();
        Self {
            result: match result {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(error)) => Err(ReadError::Package(error)),
                Err(error) => Err(ReadError::Host(error)),
            },
            chain_reads: call.reads.load(Ordering::Relaxed),
            http: std::mem::take(&mut ledger.records),
            unanswered: ledger.unanswered,
            quotes: Quotes::new(),
            venue: VenueFacts::default(),
            perps: Perps::new(),
            facts: Vec::new(),
        }
    }
}

/// Why a reader call failed: the package's own error, or the host's
/// (a limit, a refusal, a trap).
#[derive(Debug)]
pub enum ReadError {
    Package(ToolError),
    Host(Error),
}

impl Sandbox {
    pub fn new() -> wasmtime::Result<Self> {
        Self::build(None)
    }

    /// A sandbox whose compiled components persist in `dir`, so a restart
    /// loads a release it compiled before without compiling it again
    /// ([`PackageModule::new`] reads the cache; [`Sandbox::precompile`]
    /// never does).
    pub fn cached(dir: &Path) -> wasmtime::Result<Self> {
        let mut config = CacheConfig::new();
        config
            .with_directory(dir)
            .with_files_total_size_soft_limit(CACHE_BYTES)
            .with_file_count_soft_limit(CACHE_FILES);
        Self::build(Some(Cache::new(config)?))
    }

    fn build(cache: Option<Cache>) -> wasmtime::Result<Self> {
        let mut pool = PoolingAllocationConfig::default();
        pool.total_component_instances(256)
            .total_core_instances(1024)
            .total_memories(256)
            .total_tables(1024)
            .total_stacks(256)
            .max_memories_per_component(1)
            .max_tables_per_component(4)
            .table_elements(10_000)
            .max_memory_size(Limits::MAX_MEMORY);
        let mut config = Config::new();
        config
            .wasm_component_model(true)
            .epoch_interruption(true)
            .allocation_strategy(InstanceAllocationStrategy::Pooling(pool))
            .cache(cache.clone());
        let engine = Engine::new(&config)?;
        let linker = Self::linker(&engine)?;
        let ticker = Arc::new(AtomicBool::new(true));
        let (running, ticking) = (ticker.clone(), engine.clone());
        std::thread::Builder::new()
            .name("aomi-sandbox-epoch".into())
            .spawn(move || {
                while running.load(Ordering::Relaxed) {
                    std::thread::sleep(EPOCH_TICK);
                    ticking.increment_epoch();
                }
            })?;
        Ok(Self {
            engine,
            cache,
            linker,
            pacer: Arc::default(),
            resolve: Arc::default(),
            ticker,
        })
    }

    fn linker(engine: &Engine) -> wasmtime::Result<Linker<CallState>> {
        use wasmtime_wasi::cli::{WasiCli, WasiCliView};
        use wasmtime_wasi::clocks::{WasiClocks, WasiClocksView};
        use wasmtime_wasi::p2::bindings::{cli, clocks, random};
        use wasmtime_wasi::random::{WasiRandom, WasiRandomView};
        let mut l = Linker::new(engine);
        clocks::wall_clock::add_to_linker::<_, WasiClocks>(&mut l, CallState::clocks)?;
        clocks::monotonic_clock::add_to_linker::<_, WasiClocks>(&mut l, CallState::clocks)?;
        random::random::add_to_linker::<_, WasiRandom>(&mut l, CallState::random)?;
        random::insecure_seed::add_to_linker::<_, WasiRandom>(&mut l, CallState::random)?;
        // Rust std links these. The context has an empty environment, no
        // arguments, empty stdin, discarded stdout/stderr and no terminals; `exit`
        // ends the call as a trap.
        cli::environment::add_to_linker::<_, WasiCli>(&mut l, CallState::cli)?;
        cli::exit::add_to_linker::<_, WasiCli>(&mut l, CallState::cli)?;
        cli::stdin::add_to_linker::<_, WasiCli>(&mut l, CallState::cli)?;
        cli::stdout::add_to_linker::<_, WasiCli>(&mut l, CallState::cli)?;
        cli::stderr::add_to_linker::<_, WasiCli>(&mut l, CallState::cli)?;
        cli::terminal_input::add_to_linker::<_, WasiCli>(&mut l, CallState::cli)?;
        cli::terminal_output::add_to_linker::<_, WasiCli>(&mut l, CallState::cli)?;
        cli::terminal_stdin::add_to_linker::<_, WasiCli>(&mut l, CallState::cli)?;
        cli::terminal_stdout::add_to_linker::<_, WasiCli>(&mut l, CallState::cli)?;
        cli::terminal_stderr::add_to_linker::<_, WasiCli>(&mut l, CallState::cli)?;
        wasmtime_wasi_io::add_to_linker_async(&mut l)?;
        wasmtime_wasi_http::p2::add_only_http_to_linker_async(&mut l)?;
        secrets::add_to_linker::<_, HasSelf<_>>(&mut l, |s| s)?;
        chain::add_to_linker::<_, HasSelf<_>>(&mut l, |s| s)?;
        simulation::add_to_linker::<_, HasSelf<_>>(&mut l, |s| s)?;
        crate::bindings::aomi::package::quotes::add_to_linker::<_, HasSelf<_>>(&mut l, |s| s)?;
        venue::add_to_linker::<_, HasSelf<_>>(&mut l, |s| s)?;
        crate::bindings::aomi::package::facts::add_to_linker::<_, HasSelf<_>>(&mut l, |s| s)?;
        log::add_to_linker::<_, HasSelf<_>>(&mut l, |s| s)?;
        crate::bindings::aomi::package::managed_wallet::add_to_linker::<_, HasSelf<_>>(
            &mut l,
            |s| s,
        )?;
        continuation::add_to_linker::<_, HasSelf<_>>(&mut l, |s| s)?;
        trace::add_to_linker::<_, HasSelf<_>>(&mut l, |s| s)?;
        Ok(l)
    }

    /// A fixture sandbox. Only explicit loopback overrides can receive HTTP.
    /// With no overrides, even a package's allowed hosts are refused before DNS.
    #[cfg(feature = "test-resolve")]
    pub fn local_only() -> wasmtime::Result<Self> {
        let mut sandbox = Self::new()?;
        Arc::make_mut(&mut sandbox.resolve).local_only = true;
        Ok(sandbox)
    }

    /// Test-only: send requests for the allowed `host` to a local plain-HTTP
    /// address instead of resolving it (curl `--resolve` style). The allowlist,
    /// pacing, injection and recording still run.
    #[cfg(feature = "test-resolve")]
    pub fn resolve(&mut self, host: &str, addr: SocketAddr) {
        Arc::make_mut(&mut self.resolve)
            .hosts
            .insert(host.to_owned(), addr);
    }

    /// The compiled-code cache: its hits and misses count loads that found a
    /// component compiled before and ones that compiled it.
    pub fn cache(&self) -> Option<&Cache> {
        self.cache.as_ref()
    }

    /// Compiles a component to the native form [`PackageModule::precompiled`] loads.
    pub fn precompile(&self, wasm: &[u8]) -> Result<Vec<u8>, Error> {
        self.engine
            .precompile_component(wasm)
            .map_err(|e| Error::new(ErrorCode::ContractMismatch, format!("compile: {e}")))
    }

    /// Runs one tool call on a fresh instance. Dropping the future cancels the
    /// call and aborts its in-flight HTTP.
    pub async fn call(
        &self,
        module: &PackageModule,
        tool: &str,
        args: &str,
        ctx: CallContext,
        services: Arc<dyn HostServices>,
    ) -> Result<CallOutput, Error> {
        if tool == "@service" {
            return Err(Error::new(
                ErrorCode::SignNotDeclared,
                "reserved entry point",
            ));
        }
        if ctx.public
            && let Some(slot) = module
                .config
                .secrets
                .iter()
                .find(|s| s.required && s.owner == SecretOwner::Person)
        {
            return Err(Error::new(
                ErrorCode::ContinueInDm,
                format!(
                    "{} needs your own key; continue in a direct chat",
                    slot.name
                ),
            ));
        }
        let call = self.scope(
            Entry::Tool,
            &module.pace_key,
            &module.config,
            &module.digest,
            module.limits,
            ctx,
            services,
        );
        self.invoke(module, call, tool, args).await
    }

    /// The caller verifies the exact release and limits the request import
    /// to the current operation. No secrets or ordinary HTTP for signing.
    /// Public portfolio reads have their own HTTP budget and no credentials.
    pub async fn service(
        &self,
        module: &PackageModule,
        args: &str,
        ctx: CallContext,
        services: Arc<dyn HostServices>,
        portfolio: bool,
    ) -> Result<CallOutput, Error> {
        let config = module.config.for_service(portfolio)?;
        let pace_key = format!("service:{}", module.pace_key);
        let call = self.scope(
            Entry::Service,
            &pace_key,
            &Arc::new(config),
            &module.digest,
            module.limits,
            ctx,
            services,
        );
        self.invoke(module, call, "@service", args).await
    }

    async fn invoke(
        &self,
        module: &PackageModule,
        call: Call,
        tool: &str,
        args: &str,
    ) -> Result<CallOutput, Error> {
        let call = Arc::new(call);
        let ctx = &call.ctx;
        let result = self
            .run(
                &module.pre,
                call.clone(),
                async |package: &Package, store: &mut Store<CallState>| {
                    package.call_call_tool(store, tool, args, ctx).await
                },
            )
            .await?;
        let records = std::mem::take(&mut *call.ledger.lock().unwrap()).records;
        let mut trace = call.trace.lock().unwrap().take();
        let result = match result {
            Ok(outcome) => Ok(outcome.check(&module.limits)?),
            Err(error) => {
                trace = None;
                Err(ToolError {
                    message: call.redact(&error.message),
                    code: error.code,
                })
            }
        };
        if let Some(summary) = trace.take() {
            trace = Some(summary.bounded(crate::trace::redactor(call.accessed().await)));
        }
        Ok(CallOutput {
            result,
            records,
            trace,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn scope(
        &self,
        entry: Entry,
        pace_key: &str,
        config: &Arc<PackageConfig>,
        digest: &str,
        limits: Limits,
        ctx: CallContext,
        services: Arc<dyn HostServices>,
    ) -> Call {
        Call {
            entry,
            config: config.clone(),
            pace_key: pace_key.to_owned(),
            digest: digest.to_owned(),
            limits,
            ctx,
            services,
            pacer: self.pacer.clone(),
            resolve: self.resolve.clone(),
            secrets: Default::default(),
            ledger: Default::default(),
            trace: Default::default(),
            failure: Default::default(),
            redactions: Default::default(),
            reads: Default::default(),
            block: None,
            reader: None,
        }
    }

    /// Read-only door: is `contract` one of `reader`'s? On a fresh instance,
    /// reads only on `ctx.chain`, no wallets, no person secrets.
    pub async fn confirm(
        &self,
        module: &PackageModule,
        reader: &str,
        contract: &str,
        ctx: ReadContext,
        services: Arc<dyn HostServices>,
    ) -> ReadOutput<bool> {
        let call = self.reader_scope(module, reader, None, &ctx, services);
        let result = self
            .run(
                &module.pre,
                call.clone(),
                async |package: &Package, store: &mut Store<CallState>| {
                    package
                        .aomi_package_reader()
                        .call_confirm(store, reader, contract, &ctx)
                        .await
                },
            )
            .await;
        ReadOutput::finish(&call, result)
    }

    /// Read-only door, for a `claim: api` contract: the items `reader`'s API
    /// knows for `wallet`, which no inventory lists. Candidates only: the
    /// host passes them to [`Sandbox::read`].
    pub async fn discover(
        &self,
        module: &PackageModule,
        reader: &str,
        wallet: &str,
        ctx: ReadContext,
        services: Arc<dyn HostServices>,
    ) -> ReadOutput<Vec<Item>> {
        let call = self.reader_scope(module, reader, Some(wallet), &ctx, services);
        let result = self
            .run(
                &module.pre,
                call.clone(),
                async |package: &Package, store: &mut Store<CallState>| {
                    package
                        .aomi_package_reader()
                        .call_discover(store, reader, wallet, &ctx)
                        .await
                },
            )
            .await;
        ReadOutput::finish(&call, result)
    }

    /// Read-only door: `wallet`'s positions in the claimed `items` (JSON of the
    /// reader's item type), at `ctx`'s block.
    pub async fn read(
        &self,
        module: &PackageModule,
        reader: &str,
        items: &[Item],
        wallet: &str,
        ctx: ReadContext,
        services: Arc<dyn HostServices>,
    ) -> ReadOutput<Vec<Position>> {
        let call = self.reader_scope(module, reader, Some(wallet), &ctx, services);
        let result = self
            .run(
                &module.pre,
                call.clone(),
                async |package: &Package, store: &mut Store<CallState>| {
                    store.data_mut().quotes = Some(Quotes::new());
                    store.data_mut().venue = Some(VenueFacts::default());
                    store.data_mut().perps = Some(Perps::new());
                    store.data_mut().facts = Some(Vec::new());
                    let result = package
                        .aomi_package_reader()
                        .call_read(&mut *store, reader, items, wallet, &ctx)
                        .await?;
                    let state = store.data_mut();
                    let quotes = state.quotes.take().unwrap_or_default();
                    let venue = state.venue.take().unwrap_or_default();
                    let perps = state.perps.take().unwrap_or_default();
                    let facts = state.facts.take().unwrap_or_default();
                    Ok(result.map(|rows| (rows, quotes, venue, perps, facts)))
                },
            )
            .await;
        let mut quotes = Quotes::new();
        let mut venue = VenueFacts::default();
        let mut perps = Perps::new();
        let mut facts = Vec::new();
        let result = result.map(|r| {
            r.map(|(rows, reported, accounts, held, said)| {
                quotes = matching_quotes(&rows, reported);
                venue = accounts;
                facts = said;
                perps = matching(&rows, held, |kind, _| kind == PositionKind::Perp);
                rows
            })
        });
        ReadOutput {
            quotes,
            venue,
            perps,
            facts,
            ..ReadOutput::finish(&call, result)
        }
    }

    fn reader_scope(
        &self,
        module: &PackageModule,
        reader: &str,
        holder: Option<&str>,
        ctx: &ReadContext,
        services: Arc<dyn HostServices>,
    ) -> Arc<Call> {
        let block = ctx.block;
        let grants = &module.config.readers;
        let reader = (!grants.is_empty()).then(|| ReaderHttp {
            name: reader.to_owned(),
            grants: grants.get(reader).cloned().unwrap_or_default(),
            holder: holder.map(|address| Holder {
                address: address.to_owned(),
                evm: matches!(ctx.chain, crate::Chain::Evm(_)),
            }),
        });
        let ctx = CallContext {
            call_id: "read".into(),
            thread_id: String::new(),
            account_id: None,
            agent_id: String::new(),
            wallets: Vec::new(),
            chains: vec![ctx.chain.clone()],
            public: true,
            continuation: None,
        };
        Arc::new(Call {
            block,
            reader,
            ..self.scope(
                Entry::Reader,
                &module.pace_key,
                &module.config,
                &module.digest,
                module.limits,
                ctx,
                services,
            )
        })
    }

    /// Instantiates and runs one export under the call's deadline.
    async fn run<T>(
        &self,
        pre: &PackagePre<CallState>,
        call: Arc<Call>,
        export: impl AsyncFnOnce(&Package, &mut Store<CallState>) -> wasmtime::Result<T>,
    ) -> Result<T, Error> {
        let timeout = call.limits.timeout;
        let mut store = Store::new(&self.engine, CallState::new(call));
        store.limiter(|state| state);
        store.set_epoch_deadline(1);
        store.epoch_deadline_async_yield_and_update(1);
        let result = tokio::time::timeout(timeout, async {
            let package = pre.instantiate_async(&mut store).await?;
            export(&package, &mut store).await
        })
        .await;
        store.into_data().settle(result)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.ticker.store(false, Ordering::Relaxed);
    }
}

impl PackageModule {
    /// Compiles, pre-links and runs `describe()` once; refuses a manifest that
    /// fails [`Manifest::check`]. `pace_key` is who the pacer charges the
    /// module's HTTP to, from `describe()` on: the publisher-qualified package
    /// id for a registry package, so packages that share a name under two
    /// publishers never share a bucket; otherwise the package name.
    pub async fn new(
        sandbox: &Sandbox,
        wasm: &[u8],
        config: PackageConfig,
        pace_key: String,
    ) -> Result<Self, Error> {
        let component = Component::new(&sandbox.engine, wasm)
            .map_err(|e| Error::new(ErrorCode::ContractMismatch, format!("compile: {e}")))?;
        let digest = hex::encode(Sha256::digest(wasm));
        Self::load(sandbox, digest, component, config, pace_key).await
    }

    /// As [`PackageModule::new`], from [`Sandbox::precompile`] output.
    ///
    /// # Safety
    ///
    /// `precompiled` must be bytes [`Sandbox::precompile`] produced and that were
    /// stored where nothing else can write them: wasmtime runs them as native code
    /// without validating them.
    pub async unsafe fn precompiled(
        sandbox: &Sandbox,
        digest: String,
        precompiled: &[u8],
        config: PackageConfig,
        pace_key: String,
    ) -> Result<Self, Error> {
        // SAFETY: the caller guarantees the bytes come from `Sandbox::precompile`.
        let component = unsafe { Component::deserialize(&sandbox.engine, precompiled) }
            .map_err(|e| Error::new(ErrorCode::ContractMismatch, format!("load: {e}")))?;
        Self::load(sandbox, digest, component, config, pace_key).await
    }

    async fn load(
        sandbox: &Sandbox,
        digest: String,
        component: Component,
        config: PackageConfig,
        pace_key: String,
    ) -> Result<Self, Error> {
        config.validate()?;
        let mismatch =
            |e: wasmtime::Error| Error::new(ErrorCode::ContractMismatch, format!("link: {e}"));
        let pre = PackagePre::new(
            sandbox
                .linker
                .instantiate_pre(&component)
                .map_err(mismatch)?,
        )
        .map_err(mismatch)?;
        let limits = Limits::new(&config.limits);
        let config = Arc::new(config);
        let ctx = CallContext {
            call_id: "describe".into(),
            thread_id: String::new(),
            account_id: None,
            agent_id: String::new(),
            wallets: Vec::new(),
            chains: Vec::new(),
            public: true,
            continuation: None,
        };
        let call = Arc::new(sandbox.scope(
            Entry::Describe,
            &pace_key,
            &config,
            &digest,
            limits,
            ctx,
            Arc::new(NoServices),
        ));
        let manifest: Manifest = sandbox
            .run(
                &pre,
                call,
                async |package: &Package, store: &mut Store<CallState>| {
                    package.call_describe(store).await
                },
            )
            .await?;
        manifest.check(&config.package.name)?;
        if let Some(name) =
            (config.readers.keys()).find(|name| !manifest.readers.iter().any(|r| r.name == **name))
        {
            return Err(Error::new(
                ErrorCode::ContractMismatch,
                format!("permissions.readers lists {name}, which the package does not export"),
            ));
        }
        Ok(Self {
            digest,
            pace_key,
            pre,
            config,
            limits,
            manifest,
        })
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Who the pacer charges this module's HTTP (see [`PackageModule::new`]).
    pub fn pace_key(&self) -> &str {
        &self.pace_key
    }

    pub fn config(&self) -> &PackageConfig {
        &self.config
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
}

impl CallState {
    fn new(call: Arc<Call>) -> Self {
        Self {
            table: ResourceTable::new(),
            wasi: WasiCtx::builder().build(),
            http: WasiHttpCtx::new(),
            egress: Egress::new(call.clone()),
            memory: StoreLimitsBuilder::new()
                .memory_size(call.limits.memory)
                .table_elements(10_000)
                .instances(32)
                .memories(1)
                .build(),
            memory_denied: false,
            call,
            chain_reads: 0,
            simulations: 0,
            log_lines: 0,
            quotes: None,
            venue: None,
            perps: None,
            facts: None,
        }
    }

    /// Turns the raw result into the call's answer: a recorded host refusal wins,
    /// then the deadline, the memory cap and traps.
    fn settle<T>(
        self,
        result: Result<wasmtime::Result<T>, tokio::time::error::Elapsed>,
    ) -> Result<T, Error> {
        let limits = self.call.limits;
        let error = match (self.call.failure.lock().unwrap().take(), result) {
            (Some(error), _) => error,
            (None, Ok(Ok(value))) => return Ok(value),
            (None, Err(_)) => Error::new(
                ErrorCode::PackageTimeout,
                format!("the call ran past its {} s limit", limits.timeout.as_secs()),
            ),
            (None, Ok(Err(_))) if self.memory_denied => Error::new(
                ErrorCode::PackageMemory,
                format!(
                    "the call passed its {} MiB memory limit",
                    limits.memory >> 20
                ),
            ),
            (None, Ok(Err(error))) => {
                let message = if let Some(exit) = error.downcast_ref::<wasmtime_wasi::I32Exit>() {
                    format!("the package called exit({})", exit.0)
                } else if let Some(trap) = error.downcast_ref::<wasmtime::Trap>() {
                    trap.to_string()
                } else {
                    error.to_string()
                };
                Error::new(ErrorCode::PackageTrap, message)
            }
        };
        Err(Error {
            message: self.call.redact(&error.message),
            ..error
        })
    }
}

impl ResourceLimiter for CallState {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let allowed = self.memory.memory_growing(current, desired, maximum)?;
        self.memory_denied |= !allowed;
        Ok(allowed)
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        self.memory.table_growing(current, desired, maximum)
    }

    fn instances(&self) -> usize {
        self.memory.instances()
    }

    fn tables(&self) -> usize {
        self.memory.tables()
    }

    fn memories(&self) -> usize {
        self.memory.memories()
    }
}

impl WasiView for CallState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl wasmtime_wasi_io::IoView for CallState {
    fn table(&mut self) -> &mut ResourceTable {
        &mut self.table
    }
}

impl WasiHttpView for CallState {
    fn http(&mut self) -> WasiHttpCtxView<'_> {
        WasiHttpCtxView {
            ctx: &mut self.http,
            table: &mut self.table,
            hooks: &mut self.egress,
        }
    }
}

impl Call {
    /// Records a host refusal as the call's failure (the first one wins) and
    /// returns it for the package.
    pub fn refuse(&self, error: Error) -> Error {
        self.failure
            .lock()
            .unwrap()
            .get_or_insert_with(|| error.clone());
        error
    }

    /// Every secret value the call fetched: injected, signed with, checked or revealed.
    pub async fn accessed(&self) -> Vec<String> {
        let secrets = self.secrets.lock().await;
        secrets.values().flatten().cloned().collect()
    }

    pub fn reveal(&self, value: &str) {
        self.redactions.lock().unwrap().push(value.to_owned());
    }

    pub fn redact(&self, text: &str) -> String {
        self.redactions
            .lock()
            .unwrap()
            .iter()
            .fold(text.to_owned(), |text, value| {
                text.replace(value.as_str(), "[redacted]")
            })
    }
}

impl Manifest {
    /// The `describe()` checks of the WIT: the world version, unique
    /// `[a-z0-9_]` short names at most 64 bytes after the `<package>_` prefix,
    /// and schemas that are JSON objects.
    fn check(&self, package: &str) -> Result<(), Error> {
        let fail = |message: String| {
            Err(Error::new(
                ErrorCode::ContractMismatch,
                format!("describe(): {message}"),
            ))
        };
        if self.contract != WORLD {
            return fail(format!("world {}; this host runs {WORLD}", self.contract));
        }
        let prefix = package.replace('-', "_");
        for (i, tool) in self.tools.iter().enumerate() {
            let name = &tool.name;
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                return fail(format!("tool name {name:?} is not [a-z0-9_]"));
            }
            if prefix.len() + 1 + name.len() > NAME_LIMIT {
                return fail(format!(
                    "tool name {prefix}_{name} is over {NAME_LIMIT} bytes"
                ));
            }
            if self.tools[..i].iter().any(|t| t.name == *name) {
                return fail(format!("tool {name} is declared twice"));
            }
            if !serde_json::from_str::<serde_json::Value>(&tool.schema).is_ok_and(|s| s.is_object())
            {
                return fail(format!("tool {name} schema is not a JSON object"));
            }
        }
        for (i, reader) in self.readers.iter().enumerate() {
            let name = &reader.name;
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                return fail(format!("reader name {name:?} is not [a-z0-9_]"));
            }
            if self.readers[..i].iter().any(|r| r.name == *name) {
                return fail(format!("reader {name} is declared twice"));
            }
        }
        Ok(())
    }
}

impl Outcome {
    /// The §9 result caps: JSON size, attachments and continuation state.
    fn check(self, limits: &Limits) -> Result<Self, Error> {
        if let Outcome::Sign(reply) = &self
            && reply.then.state.len() > limits.continuation_state
        {
            return Err(Error::new(
                ErrorCode::ResultTooLarge,
                format!(
                    "continuation state is above {} bytes",
                    limits.continuation_state
                ),
            ));
        }
        let json = self.size();
        if json > limits.result_json {
            return Err(Error::new(
                ErrorCode::ResultTooLarge,
                format!(
                    "the result is {json} bytes; the limit is {}",
                    limits.result_json
                ),
            ));
        }
        if let Outcome::Data(reply) = &self {
            let invalid = |message: String| Err(Error::new(ErrorCode::AttachmentInvalid, message));
            if reply.attachments.len() > limits.attachments {
                return invalid(format!("more than {} attachments", limits.attachments));
            }
            for (i, attachment) in reply.attachments.iter().enumerate() {
                if attachment.bytes.len() > limits.attachment_bytes {
                    return invalid(format!(
                        "attachment {i} is above {} bytes",
                        limits.attachment_bytes
                    ));
                }
                if !attachment.kind.matches(&attachment.bytes) {
                    return invalid(format!("attachment {i} is not a {:?}", attachment.kind));
                }
                if attachment
                    .caption
                    .as_ref()
                    .is_some_and(|c| c.chars().count() > 1024)
                {
                    return invalid(format!("attachment {i} caption is above 1024 characters"));
                }
            }
        }
        Ok(self)
    }

    /// Bytes of every string, JSON and byte field except attachments.
    fn size(&self) -> usize {
        let opt = |text: &Option<String>| text.as_deref().map_or(0, str::len);
        match self {
            Outcome::Data(reply) => reply.value.len(),
            Outcome::Prepared(reply) => {
                let txs = reply.txs.iter().map(|tx| {
                    tx.args.len()
                        + tx.follow_up
                            .as_ref()
                            .map_or(0, |f| f.tool.len() + f.note.len() + f.data.len())
                });
                let rules = reply.failure_rules.iter().map(|rule| {
                    rule.any_of.iter().map(String::len).sum::<usize>()
                        + rule.classification.len()
                        + rule.advice.len()
                });
                reply.summary.len() + txs.sum::<usize>() + rules.sum::<usize>()
            }
            Outcome::Sign(reply) => {
                let request = match &reply.request {
                    SignRequest::EvmTypedData(r) => r.typed_data.len() + r.description.len(),
                    SignRequest::EvmPersonal(r) => {
                        let d = &r.domain;
                        r.message.len()
                            + r.description.len()
                            + d.app.len()
                            + opt(&d.verifying_contract)
                            + opt(&d.purpose)
                            + opt(&r.request_kind)
                    }
                    SignRequest::SvmMessage(r) => {
                        let d = &r.domain;
                        r.message.len()
                            + r.description.len()
                            + d.app.len()
                            + opt(&d.cluster)
                            + opt(&d.program_id)
                            + opt(&d.nonce)
                            + opt(&d.purpose)
                            + opt(&r.kind)
                    }
                };
                let then = &reply.then;
                reply.summary.len() + request + then.tool.len() + then.note.len() + then.state.len()
            }
        }
    }
}

impl crate::bindings::aomi::package::types::ImageType {
    fn matches(self, bytes: &[u8]) -> bool {
        match self {
            Self::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            Self::Jpeg => bytes.starts_with(b"\xff\xd8\xff"),
        }
    }
}

/// `describe()` runs with no secrets, reads or simulations.
struct NoServices;

#[async_trait::async_trait]
impl HostServices for NoServices {
    async fn secret(&self, _: &str, _: &str, _: SecretOwner, _: Option<&str>) -> Option<String> {
        None
    }

    async fn evm_read(
        &self,
        _: u64,
        _: &View,
        _: &str,
        _: &serde_json::Value,
    ) -> Result<ReadReply, Error> {
        Err(Error::new(
            ErrorCode::ChainReadFailed,
            "no chain reads in describe()",
        ))
    }

    async fn svm_read(&self, _: &str, _: &str, _: &serde_json::Value) -> Result<ReadReply, Error> {
        Err(Error::new(
            ErrorCode::ChainReadFailed,
            "no chain reads in describe()",
        ))
    }

    async fn simulate(&self, _: &SimRequest) -> Result<SimResult, Error> {
        Err(Error::new(
            ErrorCode::ChainReadFailed,
            "no simulations in describe()",
        ))
    }
}
