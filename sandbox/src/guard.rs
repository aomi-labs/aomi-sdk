//! Runs a package's guards (the WIT `guard` interface) and opens the calls
//! that carry other calls (`wrap`). Both are pure functions of the call, so
//! they run apart from tools: on their own engine,
//! synchronously, with fuel instead of a clock, and with every import cut
//! but the seeds and the empty environment Rust's std reads to start. The
//! same call gives the same answer wherever it runs.

use std::path::Path;

use wasmtime::component::{Component, Instance, InstancePre, Linker};
use wasmtime::{Cache, CacheConfig, Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

use crate::{Error, ErrorCode};

mod bindings {
    wasmtime::component::bindgen!({
        inline: "package aomi:host;
            world guards {
                export aomi:%package/guard@2.7.0;
                export aomi:%package/wrap@2.7.0;
            }",
        path: "wit",
        world: "aomi:host/guards",
        additional_derives: [PartialEq],
    });
}

pub use bindings::exports::aomi::package::guard::{
    Account, Call, EvmCall, Finding, Instruction, Operation, Quote, Report, Severity,
    SvmTransaction,
};
pub use bindings::exports::aomi::package::wrap::Opened;
use bindings::exports::aomi::package::{guard, wrap};

/// About a tenth of a second of work.
const FUEL: u64 = 400_000_000;
const MEMORY: usize = 64 << 20;
/// What a report may hold: findings, gaps and known instructions each, and
/// the characters of one line.
const LINES: usize = 64;
const LINE: usize = 300;
const SAYS: usize = 80;
/// The most calls one call carries.
const STEPS: usize = 64;

/// Compiles and runs guards. One per process.
pub struct Guards {
    engine: Engine,
}

/// One release's guards, compiled.
pub struct GuardModule {
    pre: InstancePre<StoreLimits>,
    guard: guard::GuestIndices,
    /// `None` for a component built before `aomi:package` 2.7.
    wrap: Option<wrap::GuestIndices>,
    names: Vec<String>,
    wraps: Vec<String>,
}

impl Guards {
    /// `cache`: a folder that keeps compiled components across restarts.
    pub fn new(cache: Option<&Path>) -> wasmtime::Result<Self> {
        let cache = cache.map(|dir| {
            let mut config = CacheConfig::new();
            config.with_directory(dir);
            Cache::new(config)
        });
        let mut config = Config::new();
        config
            .wasm_component_model(true)
            .consume_fuel(true)
            .cache(cache.transpose()?);
        Ok(Self {
            engine: Engine::new(&config)?,
        })
    }

    /// Compiles component `wasm` and reads its guards' names and the tools
    /// whose calls it opens. An error for a
    /// component that exports none (built before `aomi:package` 2.6).
    pub fn load(&self, wasm: &[u8]) -> Result<GuardModule, Error> {
        let mismatch = |e: wasmtime::Error| Error::new(ErrorCode::ContractMismatch, e.to_string());
        let component = Component::new(&self.engine, wasm).map_err(mismatch)?;
        let pre = Self::linker(&self.engine, &component)
            .and_then(|linker| linker.instantiate_pre(&component))
            .map_err(mismatch)?;
        let guard = guard::GuestIndices::new(&pre).map_err(mismatch)?;
        let wraps = (component.component_type().exports(&self.engine))
            .any(|(name, _)| name.starts_with("aomi:package/wrap@"));
        let wrap = (wraps.then(|| wrap::GuestIndices::new(&pre)).transpose()).map_err(mismatch)?;
        let mut module = GuardModule {
            pre,
            guard,
            wrap,
            names: Vec::new(),
            wraps: Vec::new(),
        };
        module.names = module.guard(|guards, store| guards.call_names(store))?;
        if module.wrap.is_some() {
            module.wraps = module.wrap(|wraps, store| wraps.call_tools(store))?;
        }
        Ok(module)
    }

    fn linker(engine: &Engine, component: &Component) -> wasmtime::Result<Linker<StoreLimits>> {
        let mut linker = Linker::new(engine);
        linker
            .instance("wasi:random/insecure-seed@0.2.12")?
            .func_wrap("insecure-seed", |_, (): ()| Ok(((0u64, 0u64),)))?;
        linker
            .instance("wasi:random/random@0.2.12")?
            .func_wrap("get-random-u64", |_, (): ()| Ok((0u64,)))?;
        linker
            .instance("wasi:cli/environment@0.2.12")?
            .func_wrap("get-environment", |_, (): ()| {
                Ok((Vec::<(String, String)>::new(),))
            })?;
        linker.define_unknown_imports_as_traps(component)?;
        Ok(linker)
    }
}

impl GuardModule {
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Runs `guard` on `call`. An error, the guard's own or a limit, says it
    /// could not judge the call.
    pub fn check(&self, guard: &str, call: &Call) -> Result<Report, Error> {
        let report = self
            .guard(|guards, store| guards.call_check(store, guard, call))?
            .map_err(|e| refused(&e.code, &e.message))?;
        if [report.findings.len(), report.gaps.len(), report.known.len()]
            .iter()
            .any(|len| *len > LINES)
        {
            let message = format!("the guard reported more than {LINES} lines");
            return Err(Error::new(ErrorCode::ResultTooLarge, message));
        }
        Ok(Report {
            findings: (report.findings.into_iter())
                .map(|f| Finding {
                    message: cut(f.message, LINE),
                    ..f
                })
                .collect(),
            gaps: report.gaps.into_iter().map(|gap| cut(gap, LINE)).collect(),
            says: (report.says)
                .map(|words| cut(words, SAYS))
                .filter(|words| !words.is_empty()),
            known: report.known,
        })
    }

    /// The tools whose EVM calls it opens.
    pub fn wraps(&self) -> &[String] {
        &self.wraps
    }

    /// The calls `wallet` makes inside `call`, which `tool` prepared, and who
    /// brings them. An error says the call could not be read completely.
    pub fn open(&self, tool: &str, call: &EvmCall, wallet: &str) -> Result<Opened, Error> {
        let opened = self
            .wrap(|wraps, store| wraps.call_open(store, tool, call, wallet))?
            .map_err(|e| refused(&e.code, &e.message))?;
        if opened.steps.is_empty() {
            return Err(Error::new(
                ErrorCode::PackageTrap,
                "the package found no calls inside".to_owned(),
            ));
        }
        if opened.steps.len() > STEPS {
            let message = format!("the call carries more than {STEPS} calls");
            return Err(Error::new(ErrorCode::ResultTooLarge, message));
        }
        Ok(opened)
    }

    /// `call` with the finished permission `context` in its place. An error
    /// when the sealed call goes elsewhere or opens to anything else.
    pub fn seal(
        &self,
        tool: &str,
        call: &EvmCall,
        wallet: &str,
        context: &[u8],
    ) -> Result<EvmCall, Error> {
        let sealed = self
            .wrap(|wraps, store| wraps.call_seal(store, tool, call, wallet, context))?
            .map_err(|e| refused(&e.code, &e.message))?;
        let target = |call: &EvmCall| (call.chain_id, call.to.clone(), call.value.clone());
        if target(&sealed) != target(call)
            || self.open(tool, &sealed, wallet)? != self.open(tool, call, wallet)?
        {
            return Err(Error::new(
                ErrorCode::PackageTrap,
                "sealing changed more than the permission".to_owned(),
            ));
        }
        Ok(sealed)
    }

    fn guard<T>(
        &self,
        call: impl FnOnce(&guard::Guest, &mut Store<StoreLimits>) -> wasmtime::Result<T>,
    ) -> Result<T, Error> {
        self.run(|instance, store| {
            let guest = self.guard.load(&mut *store, instance)?;
            call(&guest, store)
        })
    }

    fn wrap<T>(
        &self,
        call: impl FnOnce(&wrap::Guest, &mut Store<StoreLimits>) -> wasmtime::Result<T>,
    ) -> Result<T, Error> {
        let Some(wrap) = &self.wrap else {
            let message = "the package opens no calls".to_owned();
            return Err(Error::new(ErrorCode::ContractMismatch, message));
        };
        self.run(|instance, store| {
            let guest = wrap.load(&mut *store, instance)?;
            call(&guest, store)
        })
    }

    /// One call on a fresh instance.
    fn run<T>(
        &self,
        call: impl FnOnce(&Instance, &mut Store<StoreLimits>) -> wasmtime::Result<T>,
    ) -> Result<T, Error> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MEMORY)
            .table_elements(10_000)
            .instances(32)
            .build();
        let mut store = Store::new(self.pre.engine(), limits);
        store.limiter(|limits| limits);
        store
            .set_fuel(FUEL)
            .and_then(|()| {
                let instance = self.pre.instantiate(&mut store)?;
                call(&instance, &mut store)
            })
            .map_err(|e| {
                let code = match e.downcast_ref::<wasmtime::Trap>() {
                    Some(wasmtime::Trap::OutOfFuel) => ErrorCode::PackageTimeout,
                    _ => ErrorCode::PackageTrap,
                };
                Error::new(code, e.root_cause().to_string())
            })
    }
}

/// The package's own error.
fn refused(code: &str, message: &str) -> Error {
    Error::new(
        ErrorCode::PackageTrap,
        cut(format!("{code}: {message}"), LINE),
    )
}

/// `text` on one line of at most `limit` characters.
fn cut(text: String, limit: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(limit) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}
