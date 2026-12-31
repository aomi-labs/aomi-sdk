//! Runs a package's guards (the WIT `guard` interface). A guard is a pure
//! function of the call, so it runs apart from tools: on its own engine,
//! synchronously, with fuel instead of a clock, and with every import cut
//! but the seeds and the empty environment Rust's std reads to start. The
//! same call gives the same report wherever it runs.

use std::path::Path;

use wasmtime::component::{Component, Linker};
use wasmtime::{Cache, CacheConfig, Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

use crate::{Error, ErrorCode};

mod bindings {
    wasmtime::component::bindgen!({
        inline: "package aomi:host;
            world guards { export aomi:%package/guard@2.6.0; }",
        path: "wit",
        world: "aomi:host/guards",
        additional_derives: [PartialEq],
    });
}

use bindings::GuardsPre;
pub use bindings::exports::aomi::package::guard::{
    Account, Call, EvmCall, Finding, Instruction, Operation, Quote, Report, Severity,
    SvmTransaction,
};

/// About a tenth of a second of work.
const FUEL: u64 = 400_000_000;
const MEMORY: usize = 64 << 20;
/// What a report may hold: findings, gaps and known instructions each, and
/// the characters of one line.
const LINES: usize = 64;
const LINE: usize = 300;
const SAYS: usize = 80;

/// Compiles and runs guards. One per process.
pub struct Guards {
    engine: Engine,
}

/// One release's guards, compiled.
pub struct GuardModule {
    pre: GuardsPre<StoreLimits>,
    names: Vec<String>,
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

    /// Compiles component `wasm` and reads its guards' names. An error for a
    /// component that exports none (built before `aomi:package` 2.6).
    pub fn load(&self, wasm: &[u8]) -> Result<GuardModule, Error> {
        let mismatch = |e: wasmtime::Error| Error::new(ErrorCode::ContractMismatch, e.to_string());
        let component = Component::new(&self.engine, wasm).map_err(mismatch)?;
        let pre = Self::linker(&self.engine, &component)
            .and_then(|linker| linker.instantiate_pre(&component))
            .and_then(GuardsPre::new)
            .map_err(mismatch)?;
        let mut module = GuardModule {
            pre,
            names: Vec::new(),
        };
        module.names = module.run(|guards, store| guards.call_names(store))?;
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
            .run(|guards, store| guards.call_check(store, guard, call))?
            .map_err(|e| {
                let message = format!("{}: {}", e.code, e.message);
                Error::new(ErrorCode::PackageTrap, cut(message, LINE))
            })?;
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

    /// One call on a fresh instance.
    fn run<T>(
        &self,
        call: impl FnOnce(
            &bindings::exports::aomi::package::guard::Guest,
            &mut Store<StoreLimits>,
        ) -> wasmtime::Result<T>,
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
                let guards = self.pre.instantiate(&mut store)?;
                call(guards.aomi_package_guard(), &mut store)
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

/// `text` on one line of at most `limit` characters.
fn cut(text: String, limit: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(limit) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}
