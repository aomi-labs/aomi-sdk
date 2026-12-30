# aomi-sandbox

Runs Aomi packages: WASM components built against `aomi:package@1.x` (served: 1.2.0)
(`wit/package.wit`, major 1; `SERVED` lists the versions it links, `wit/CONTRACT.md` §15 the
rules for adding one). It depends on
nothing from Aomi beyond `wit/` (a link to the SDK's `sdk/wit`); the host plugs in
through the `HostServices` trait. Without the default `runtime` feature it holds only the
config types, limits and error codes.

- `Sandbox` is process-wide: a wasmtime engine with the pooling allocator and epoch
  interruption, a 10 ms epoch ticker thread, the linker for every import of the
  world, and the pacing buckets shared by all calls of a package.
- `PackageModule` is one compiled release: digest, pre-linked instance, its
  `PackageConfig` (the enforced part of `aomi.toml`, `serde::Deserialize` from the
  real file) and the `describe()` manifest. Loading refuses (`contract_mismatch`)
  a manifest whose `contract` is not 1, whose short names are not unique
  `[a-z0-9_]` or exceed 64 bytes as `<package>_<tool>`, or whose schemas are not
  JSON objects. A tool's `schema` there is as the component reports it, with its
  output schema inside; `split_tool_schema` separates the two.
- `HostServices` supplies secret values (lazily, once per slot per call), chain
  reads and simulations after the sandbox's own checks.

## Call API

```rust
let sandbox = Sandbox::new()?;
let module = PackageModule::new(&sandbox, &wasm, config).await?;
// or: Sandbox::precompile at publish, then unsafe PackageModule::precompiled at load
let output = sandbox.call(&module, "quote", args_json, ctx, services).await?;
// output.result:  Ok(Outcome) or the package's own Err(ToolError)
// output.records: every HttpRecord of the call; prepared-tx.evidence is a seq here
```

A host refusal is `Err(Error)`, which displays as `[code] message` with a code from
CONTRACT.md §9. A refusal inside a host function is also returned to the package,
but it still fails the call; only `chain_read_failed` (the backend's own failure)
is left for the package to handle. Each call runs on a fresh instance with the
limits in `Limits` (raised by `[limits]`, clamped to the maxima). Dropping the
future cancels the call and aborts its in-flight HTTP; the deadline does the same.

`wasi:http` admits only HTTPS on port 443 to exact `[network] hosts` that resolve
to public addresses, paces per `[[network.pace]]`, records each reply before
injecting secret slots, refuses redirects and sets `aomi-record: <seq>` on every
response the package sees. Reply bodies count against one per-call byte budget as
they arrive, across concurrent requests. A 429 pauses the host's bucket, and
requests already waiting for a token honour the pause.

## Tests

`aomi-dev cargo test -p aomi-sandbox` runs the abuse fixture against the limits.
The fixture's source and rebuild steps are in `tests/guests/README.md`. The
`test-resolve` feature, enabled only for this crate's tests, sends an allowed host
to a local plain-HTTP mock.
