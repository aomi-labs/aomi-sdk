# Changelog

## 8.1.0

`aomi-sdk`, `aomi-sdk-macros`, `aomi-spec`, `aomi-sandbox` and `aomi-build-core`. The contract is
`aomi:package@1.1.0` (`sdk/wit/CONTRACT.md` §16, §17): `continuation.signed-transaction`, and
titles, names and tokens for display. Components built for 1.0 link unchanged, and a manifest
that uses a 1.1 display key needs `engine = "^1.1"`.

### Added

- `continuation.signed-transaction` (WIT `continuation` interface,
  `aomi_sandbox::HostServices::continuation_signed_transaction`): the signed
  payload of the call's resolved venue-broadcast commit while it awaits
  broadcast. A prepared transaction leg may set `"broadcaster": "venue"` when
  it carries a `follow-up`.
- `svm`: decode Solana v1 (SIMD-0385) transactions, and resolve a v1 config
  into compute budget instructions. `chain.svm-read` also allows
  getMultipleAccounts, getTokenLargestAccounts, getTokenSupply, getSlot,
  getBlock and getProgramAccounts, with SDK helpers for each.
- EVM `[onchain]` checks accept lists such as `mode = [1, 2]`, tuple fields
  such as `"arg.field"`, and `"$nonzero"` on scalar values. `"$wallet"` also
  matches a left-padded `bytes32` recipient. `warn.<fn>` reports mismatches
  without blocking. Solana keeps its existing scalar `"$wallet"` and
  `token_owner` checks. Existing compiled single-value blocking checks
  keep their serialized form.
- `[onchain.<label>]`: `name` (at most 32 characters), `icon` (a monochrome SVG, checked as the
  package icon), `token` (`"aomi/tokens"` for a token Aomi's registry names, or `{ symbol, name,
  decimals, icon?, underlying? }` for the package's own; decimals one number or per chain),
  `account = true` (a plain Solana account), titles for reads (EVM view and pure functions,
  Solana account types) and `[onchain.<label>.amounts]` (an integer argument, or a read's
  `result.<output>`, bound to a token argument's decimals or `native`).
- Title placeholders: `{arg}` (inputs by interface name, tuple members as `{arg.member}`, Solana
  accounts too), `{arg.name}` (a token's full name), `{result.<output>}` / `{result.0}` (reads
  and data tools only), `{chain}`. The build refuses a placeholder that names nothing or a name
  two values share, an integer bound to no token, any other type, an output on a write or a
  `writes = true` tool, invisible or control characters, and a title wider than 48 (characters,
  each placeholder counted as 6). A release a 1.0 host could run keeps 1.0's title rule.
- `[package] onchain = "onchain.toml"`: more `[onchain]` sections in a file of the same schema,
  merged; a label in both is refused. The release row's manifest holds the merged sections.
- `[tools.<name>]`: `title`, `icon`, `group`. Tool fields carry `x-aomi` (`"chain"`, `"wallet"`,
  `"token"`, `{"token": ..}`, `{"amount": ..}`, `{"amount_raw": ..}`), written by
  `#[aomi_sdk::fields]` with `#[aomi(chain)]`, `#[aomi(token = "..")]`, `#[aomi(amount = "..")]`,
  `#[aomi(amount_raw = "..")]`, `#[aomi(wallet)]`; `Tool::result_schema` (with
  `aomi_sdk::result_schema::<T>()`) puts the result's schema under the root's `x-aomi.result`.
  The release check refuses a malformed annotation, title or group; the provider schema drops
  `x-aomi`.
- `aomi_spec::display`: the template language and the one rendering the host uses.
  `Deployment::display_call` (EVM calldata and return data), `display_ix` (a Solana
  instruction), `display_account` (a decoded Solana account at an address) and
  `display::ToolView` (checked and resolved once by `ToolView::of`; `display` with the call's
  `ToolOutcome`) return the title and typed chips
  (amount with exact `units`, vouched token, named contract, the person's wallet; never the call's
  own contract or account, nor anything unresolved) through the host's `display::Lookup`. A title
  renders only when every value resolves. Amounts are exact at any decimals.
- Token checks: `TokenRegistry::of(<aomi/tokens descriptor>)`, `Descriptor::check_tokens`,
  `Bundle::check_tokens`; `Bundle::check` takes the registry (`aomi-build-core check --tokens`).
  Under 1.1 no two `[onchain]` labels share an address.
- Icons: every 1.1 icon is static SVG shapes (an element and attribute allowlist); token icons
  at most 8 KB. The envelope's `onchain.icons` binds each contract and token icon's sha256.
- Coverage: `aomi-build-core check` prints `untitled` beside the release (model tools, `[onchain]`
  writes and skill-named reads without a title); `doctor` warns about the writes and reads.
  `Bundle::untitled`, `Descriptor::untitled`.

### Changed

- `aomi_sandbox::SERVED = ["1.1.0"]`; the WIT package is `aomi:package@1.1.0`.
- A 1.1 key needs an engine no 1.0 host could run (`^1.0.1` is refused too); detected by key
  presence (`account = false`, `amounts = {}`), 1.1 placeholders and `x-aomi` in a tool schema.
- `normalize_tool_schema` removes `x-aomi` from schema nodes only (a property named `x-aomi`
  stays).
- `Descriptor::review` and `review_ix` take a `display::Lookup` instead of a symbol function; the
  heading is the rendered title (an unvouched token shows as its short address, not the words
  before the placeholder).
- `descriptor.json` carries `name`, `icon`, `token`, `account`, `amounts` and `read_titles` when
  set; the release metadata's descriptor also keeps read outputs, Solana account types and each
  instruction's account names.

### Fixed

- `aomi build tool add` (`aomi-build-core`) and `aomi-openapi` wrote
  `aomi-sdk = "8"` (and `aomi-progenitor-client = "0.14"`) into a package
  outside a workspace that declares them. Neither is on crates.io at those
  versions, so the package did not resolve. They now write
  `{ git = "https://github.com/aomi-labs/aomi-sdk", rev = "<commit>" }`, the
  commit the binary was built from (`build.rs`: `AOMI_SDK_GIT_REV`, else
  `git rev-parse HEAD`, else `.cargo_vcs_info.json`). `SDK_ON_CRATES_IO`
  switches both back to registry versions once 8.x is published.
- Docs: `aomi-openapi` is not on crates.io, so the 8.0.0 note below that says
  `cargo install aomi-openapi` does not work. Install it with
  `cargo install --locked --git https://github.com/aomi-labs/aomi-sdk --rev 6bbd16f855dca1c257696fed220833951246138d aomi-openapi`.
  Builders outside this repository pin `aomi-sdk` to that git revision
  (`sdk/README.md`).

## 8.0.0

### Changed (breaking)

- `aomi-sdk` is the guest SDK for `aomi:package@1.0.0` (world version 1,
  `aomi_sdk::WORLD`).
  A package is a `wasm32-wasip2` component, not a native `cdylib`. The WIT is
  in `wit/`.
- One `Tool` trait (`NAME`, `DESCRIPTION`, `Args`, `AUDIENCE`, `CONTINUATION`,
  `async fn run(args, &Ctx) -> Result<Outcome>`) and `package!(..)`, which
  exports `describe` and `call-tool`.
- Tools return `Outcome::data`, `Outcome::stage` or `Outcome::sign`. A stage
  outcome adds transactions with `.tx(StageTx)`; `.then(tool, note, &state)`
  names the continuation tool, on a sign outcome (once signed, at most 16 KiB
  of state) and on a stage outcome (about the last added transaction). Routed
  returns are gone. The WIT names are unchanged (`prepared`, `follow-up`).
- The tool caller kind is `aomi_sdk::ToolAudience` (no `Audience` alias);
  `Tool::AUDIENCE` keeps its name.
- The chain features are `evm` (was `alloy`: `onchain!()`,
  `chain::evm(..).at(..).provider()`, `aomi_sdk::alloy`) and `svm`.
- The `aomi-build` binary is now `aomi-openapi`, its own crate
  (`cargo install aomi-openapi`); `aomi-sdk` has no `cli` feature and none of
  its dependencies. It generates API clients and tool stubs from OpenAPI
  specs; the `aomi build` command of the npm CLI is a different tool, and it
  is the one that publishes packages. Every subcommand takes the package
  `<name>`; `new-package` is `aomi-openapi new <name>`, which also lists
  `packages/<name>` in the root `aomi.toml` and names `aomi-sdk` from the
  workspace only when the root `Cargo.toml` declares it (else `"8"`).
  `gen-tool <name>` finds the package through the root `[[packages]]`. The
  global `--root <dir>` sets the project root.
- `aomi-openapi tighten-spec` and `test-schema` default to
  `packages/<name>/openapi.yaml`, like `gen-specs`.

### Added

- New workspace crates, public so builders run the code that judges a package:
  `aomi-spec` (the guard rule language, tool-schema rules, the `aomi.toml`,
  bundle and release checks; built-in evaluator ids in
  `spec/src/guards/evaluators.json`), `aomi-sandbox` (the package runtime the
  server runs, behind `HostServices`; `sandbox/wit` links `sdk/wit`),
  `aomi-idl` (Anchor IDL parsing) and the `aomi-build-core` binary behind
  `aomi build` (`contracts add` is now `onchain add`).
- `aomi-build-core test <folder>` (what `aomi build test` runs): every
  `fixtures/<case>.json` of a package on its built component in the real
  sandbox, with recorded HTTP, chain reads and simulations and the same strict
  verdict as `testing`; staged transactions are checked against the package's
  own `[onchain]` rows. One JSON report; a failed case fails the command.
- The workspace `Cargo.lock` is tracked; CI and `aomi-build-core` builds use
  `--locked`.
- Package versions (`sdk/wit/CONTRACT.md` §8, §14, §15). `aomi.toml`
  `[package]` takes `version = "1.4.0"` (semver, required; pre-release
  allowed, build metadata refused) and `engine = "^1.0"` (a Cargo range over
  the `aomi:package` versions the package works with, required). They
  replace `world = 1` (and `contract = 1` before it): a release stored with
  either still reads (its row and bundle are unchanged) as
  `engine = "^N.0"`; packing and publishing refuse both, and `engine` beside
  either is refused. The JSON schema has `version` and `engine`, no `world`.
- `aomi_spec::version`: `interfaces(wasm)` reads the `aomi:package/*@x.y.z`
  imports of a component (top level only), `sdk_version(wasm)` its SDK mark,
  `served`, `check_engine` (`engine_mismatch`, `engine_unsupported`),
  `check_stored` (the same check on a stored release row, for the runtime),
  `parse_version`, `parse_engine`, `default_range` and `resolve` (the release
  a range runs: live when it matches, else the newest promoted match).
  `aomi_spec` re-exports `semver`.
- `aomi_sandbox::SERVED = ["1.0.0"]`: the newest `aomi:package` version of
  each major the host links. A 2.0 is served beside 1.x.
- `Bundle::pack` takes a `BuiltBy` (`BuiltBy::spec()` outside build-core) and
  writes `provenance.json` (`aomi_spec::Provenance`: build-core version and
  revision, SDK version, imported interfaces, bundle format; canonical JSON,
  no timestamps). `Bundle::check` requires it and holds it to the component
  (`provenance_invalid`); `Bundle::open` reads a bundle without it
  (`Bundle::provenance() == None`). `Release` gains `version`, `engine` and
  `provenance`.
- `package!` marks the component with `aomi-sdk-version:<version>;` (custom
  section `aomi-sdk`).
- `RejectionCode` gains `VersionInvalid`, `EngineInvalid`, `EngineMismatch`,
  `EngineUnsupported`, `ProvenanceInvalid`, `RangeInvalid`, `RangeUnsatisfied`.
- Agents name packages by range: `packages = ["alice/price@^1.4"]` (also in
  `defaults`; not on `tag:` selectors or in `exclude`). `AgentConfig::select`
  stores bare ids and fills `versions` (written range, else the base's, else
  `^<major>` / `^0.<minor>` / `=0.0.<patch>` / `*` from the live release),
  refuses a range no promoted release matches, and returns publish warnings.
  `Listable` gains `releases` (`ListedRelease`) and `live`; `Listing` gains
  `base_versions`. A config stored without `versions` follows live releases.
- `aomi-build-core`: `init`/`new package` write `version = "0.1.0"` and
  `engine = "^1.0"`; `pack`, `check` and `test` print `version`, `engine` and
  `provenance`; `AOMI_BUILD_CORE_REV` at build time is recorded as
  `build_core_rev`.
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
