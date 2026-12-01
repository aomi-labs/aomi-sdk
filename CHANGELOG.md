# Changelog

## 8.0.0

### Changed (breaking)

- `aomi-sdk` is the guest SDK for `aomi:package@1.0.0` (contract version 1).
  A package is a `wasm32-wasip2` component, not a native `cdylib`. The WIT is
  in `wit/`.
- One `Tool` trait (`NAME`, `DESCRIPTION`, `Args`, `AUDIENCE`, `CONTINUATION`,
  `async fn run(args, &Ctx) -> Result<Outcome>`) and `package!(..)`, which
  exports `describe` and `call-tool`.
- Tools return `Outcome::data`, `Outcome::prepared` or `Outcome::sign`.
  Routed returns are gone.
- The `aomi-build` binary is now `aomi-openapi`: it generates API clients and
  tool stubs from OpenAPI specs. The `aomi build` command of the npm CLI is a
  different tool, and it is the one that publishes packages.
- `aomi-openapi tighten-spec` and `test-schema` default to
  `packages/<platform>/openapi.yaml`, like `gen-specs`.

### Added

- New workspace crates, public so builders run the code that judges a package:
  `aomi-spec` (the guard rule language, tool-schema rules, the `aomi.toml`,
  bundle and release checks; built-in evaluator ids in
  `spec/src/guards/evaluators.json`), `aomi-sandbox` (the package runtime the
  server runs, behind `HostServices`; `sandbox/wit` links `sdk/wit`),
  `aomi-idl` (Anchor IDL parsing) and the `aomi-build-core` binary behind
  `aomi build` (`contracts add` is now `onchain add`).
- `aomi.toml` `[package] world = 1` replaces `contract = 1` (the WIT world
  version; a mismatch reads "world N; this host runs 1").
- New modules over the host imports: `http` (reqwest-shaped over `wstd`;
  `Response::record()` reads the host's `aomi-record` header), `secrets`,
  `chain`, `log`.
- `http::{put, patch, delete}` and `testing::reply` for native decoding tests.
- `fixture` (feature `fixture`): the package fixture format, version 1, as
  public serde types with a JSON Schema (`fixture::schema()`, committed as
  `sdk/schema/fixture-v1.schema.json`), and the strict matching both runners
  share (`Replies`, `Exchanges`, `Expect::check`, `verdict`). The existing
  fixture files of the packages repository read unchanged and losslessly.
- A native mock host in `testing` (feature `testing`): `cargo test` runs a
  tool through `package!` against a fixture file, its host imports (`http`,
  chain reads, simulation, secrets, log) answered from the file with the
  sandbox's per-call checks and the same strict semantics.
  `testing::run_fixture!("fixtures/<case>.json")` checks one case,
  `testing::run_fixtures!("fixtures")` a folder, `testing::Case` a varied one.
- `testing::chain` (the queued chain-read fake, now public), `testing::ready`
  and `testing::block_on`.
- `aomi-progenitor-impl` and `aomi-progenitor-client`: a progenitor 0.14 fork
  whose generated clients send through `aomi_sdk::http`, compile for
  `wasm32-wasip2` and keep each reply's status, headers and record number.
  `aomi-openapi gen-client` uses them instead of progenitor and reqwest.

### Removed

- The C ABI, dynamic loading, route forwarding and the development runtime.
- The hosted deployment commands and interactive wizard of `aomi-build`.
- The former integrations and their shared client crate. Packages live in the
  packages repository.
- The four old examples; `examples/hello-reader` and `examples/keyed-header`
  replace them.
