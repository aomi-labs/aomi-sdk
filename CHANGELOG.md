# Changelog

## Unreleased

- Contract `aomi:package@2.7.0` adds the exported `wrap` interface for calls that carry other calls:
  a tool puts steps other packages prepared into one EVM call, and the host opens it to check each
  step. Implement `aomi_sdk::wrap::Wrap` and list it in `package!` (CONTRACT.md §2c).
  `aomi_sandbox::guard::GuardModule` has `wraps`, `open` and `seal`. Existing components work
  unchanged.

- Contract `aomi:package@2.6.0` adds the exported `guard` interface: a package checks calls to its
  own contracts in Rust. Implement `aomi_sdk::guard::Guard`, list it in `package!` and name it with
  `calls.<label>.guard` (CONTRACT.md §2b); existing components work unchanged. `aomi build check`
  runs a package's guards over its fixtures. `Quote::holds` says whether a venue quoted a Solana
  transaction, whatever network fee the host set.

- `aomi.yaml` call rules take `{ max: 1000 }`, `{ within: 30m }`, `{ same_as: arg }` and
  `$package` (any contract of this package on the chain). `package` is now a reserved label.
- **Breaking:** `calls.<label>.guard` no longer names a guard built into Aomi, and `guards.json`
  no longer lists `evaluators`; it holds tables only. `aomi_spec::guards::EvaluatorIds` is
  `LocalCatalogue`; `is_evaluator`, `EVALUATORS`, `EvaluatorRef` and `DeploymentDescriptors` are
  gone, and `Catalogue` answers about shared tokens only. `ArgCheck::holds` takes the time and
  `ArgCheck::wanted` the function.

- Contract `aomi:package@2.5.0` adds the `facts` import: a reader can state what
  a position earns, a pool's fee, when a claim was asked for, what a share is
  worth and who runs a vault. In the SDK: `Position` builders' `fact(..)`,
  `portfolio::state` and `ReadCtx::depth`. Existing packages load unchanged.

- `doctor` warns about `approve` and `transfer` rules on a token Aomi lists,
  which publishing refuses, and the refusal names the `aomi.yaml` keys.

- `doctor` warns about `calls` rules on a contract found by `claim`: without a
  fixed address they check nothing. The same goes for a `spender` there.

- `aomi-build-core record <folder> <case> --tool <name>` runs one tool call
  against live HTTP and RPC and writes `fixtures/<case>.json`. It replays the
  case before saving it, puts made-up values in place of secrets and never
  overwrites a case. The CLI flag follows.

- `examples/evm-lend` is a complete public package to copy: icon, names, a
  registry token and a receipt token, a guard on every write and a portfolio
  reader. It now supplies and withdraws USDC only.

- `CONTRACT.md` describes the manifest by its `aomi.yaml` keys throughout. It no
  longer says a package declares no title (`calls.<label>.titles` is checked and
  stored, and not shown), that `parts` and `uses` are refused, or that a token
  icon is capped at 8 KB (32 KB, like every icon).

- `docs/aomi-yaml-reference.mdx` is the whole `aomi.yaml` as a page, generated
  from the schema: every field, and every form an argument rule in `calls` takes.

- Every field in `aomi.schema.json` has a description, so an editor explains the
  whole of `aomi.yaml`.

- `aomi build gen` names the ABI functions it generated no call types for
  (`untyped`): those that change state and are not listed under `calls`.

- `calls.<label>: { same_as: <label> }` gives a contract every rule of another
  label (functions, warn, titles, spender, payable, guard), so similar contracts
  no longer repeat them. A host built before refuses the key. Spec 8.1.0.

- `aomi build doctor` warns about what a person would see unfinished: a package
  without an `icon`, contracts without a `name` when there are several, tokens
  without a `tokens` entry and wrappers without `underlying`. Its toolchain check
  looks at the `rustc` cargo runs, so a Homebrew Rust ahead of rustup's is named
  before the build fails.

- Contract `aomi:package@2.4.0` adds `venue.hold-position`: a perp position
  names its market, side, size and prices as the venue does.
  `Perp::holding` replaces `Perp::long`, `Perp::short` and `Perp::quoted`, and
  `aomi_sandbox::ReadOutput` returns the holdings as `perps`. Existing
  components work unchanged. SDK and sandbox 8.4.0.

Contract `aomi:package@2.3.0` combines the `venue` / `permissions.readers`
additions with `managed-wallet`, service accounts, an opaque public key
binding and a private `@service` handler for managed packages. The verification
envelope pins the exact release for wallet policies and the approved HTTP
requests for readers. Keys always start in Ask. Packages can name Arbitrum
Sepolia as `arbitrum-sepolia`. Existing 2.0, 2.1 and 2.2 guests remain
supported. SDK and sandbox 8.3.0, macros 8.2.0.

- A write check can expect a range on an integer argument,
  `amount: 1200000..=10000000000000` (both ends included, exact at 256 bits),
  and exact bytes with the signer inside on a `bytes` argument,
  `hookData: 0x…$wallet…`: the whole value, length included, with the
  signer's 20 bytes at each `$wallet`. A malformed form fails the build and
  the row check; a host built before refuses both as invalid values.

- A bytes layout can leave gaps: `$any(n)` is `n` bytes of any value, so
  `0x01$any(32)$wallet` holds for a 1, any 32 bytes, then the signer, at
  exactly that length. A layout of gaps alone needs no signer. A host built
  before refuses a layout with a gap as an invalid value.

- `aomi_actions::Refusal` types a service's refusal by the code of its error
  reply: `service_rejected` for a complete answer that breaks a rule, anything
  else unavailable. A native `testing::ChainHost` can answer a managed
  service's requests (`service_request`).

- The sandbox refuses the managed wallet in every reader call and in
  `describe`, and its request import outside the `@service` handler, whatever
  the host implements.

- `aomi.yaml` `permissions.readers` lists the exact HTTP requests each position
  reader may send: host, method, path, allowed query and body values, and the
  account it reads for. The sandbox refuses any other request with
  `http_not_granted`. The list is part of the capability envelope.
- Contract `aomi:package@2.2.0` adds the optional `venue` import: a reader
  reports a venue's own holdings and account equity as exact decimals
  (`aomi_sdk::portfolio::venue`). Existing components work unchanged.
- `aomi_sandbox::ReadOutput` returns the HTTP replies a read received (`http`,
  which replaces `used_http`), each with its arrival time and the venue's own
  time when the grant says where it is, whether a host did not answer
  (`unanswered`), and the venue facts (`venue`).

- Packages ship no TypeScript: packing refuses `modules` and `imports` in
  `aomi.yaml`. A release published with them still opens.
- SDK 8.2.2, macros 8.1.2 and progenitor crates 0.14.2 recognize Base Sepolia
  (`base-sepolia`, 84532) in the guest SDK and package manifests.
- New agents require sign-in and charge the person chatting for model use.
  Existing agents keep their configured billing and audience.
- `aomi build doctor` warns about unfinished package and skill descriptions
  and skill Markdown without failing an otherwise valid project.

- Feature `evm` keeps `syn-solidity` below 1.8, which does not build with the
  pinned alloy 1.5.7. New packages without a lockfile compile again.

- Package manifests and guest contract lookups recognize Plasma mainnet (`plasma`, chain ID 9745).
- `aomi-openapi gen-specs` and `new` exit with `3` when no searched source has a spec, and with
  `1` when a source could not answer. Before, both exited with `1` and a failed well-known
  lookup or `--from-url` was reported as "no spec found".

Contract `aomi:package@2.1.0` adds optional, typed range and perpetual quotes to
portfolio reads. Existing 2.0 readers work unchanged. The sandbox reports whether
a read used HTTP, separately from its chain read count.

Contract `aomi:package@2.0.0` (one cut, CONTRACT.md §15) now also carries the `trace`
interface of the `trace/display` line (§18): `aomi_sdk::Trace`, `Outcome::trace`,
`aomi_sandbox::trace::Summary`, `CallOutput.trace`, and a fixture's `trace` field. There is
no `trace` feature and no frozen 1.1 copy: a component imports `trace` only when it sets one.
`aomi_spec::TokenRegistry` (the live `aomi/tokens` release's tokens by address) feeds the
release check: `Bundle::check(sandbox, publisher, tokens)`.

### Changed (breaking)

- The `aomi.toml` section `[onchain.<label>]` is now `[contracts.<label>]`.
  Each table describes one contract or Solana program, and the code
  already called it a contract. There is no alias: `aomi.toml` with
  `[onchain]` is refused with `[onchain] is now [contracts]: rename the
  section`. With it, `aomi_sdk::onchain!()` is `aomi_sdk::contracts!()`,
  `aomi-build-core onchain add` is `contracts add`, `aomi build gen` writes
  `generated/contracts.ts` (`export const contracts`) and its refusal code
  is `contracts_missing`. `PackageManifest::onchain` is
  `PackageManifest::contracts`, and the release envelope's `onchain` key
  and `aomi_spec::guards::Onchain` are `contracts` and `Contracts`.
- A release with the section hashes to a new envelope. A release
  published before this change no longer opens on a host built with it:
  its archived `aomi.toml` is refused and its stored envelope no longer
  matches its hash. Publish every such package again, then approve it
  again. Releases without the section hash as before.

### Changed

- A package with a `guards.json` and `[contracts]` entries now keeps what the
  contracts compile to (writes, instructions, spenders) beside the
  evaluators and tables the `guards.json` names. Before, only the spenders
  were kept and the writes were dropped. Stored rows beside a `guards.json`
  are held to the compiled format, as rows alone are.

### Added

- `aomi_idl::ProgramSchema` unifies Solana instruction decoding and
  round-trip-verified encoding across Anchor, Shank, Native, and prefix-based
  layouts, including recursive `WrapperLayout` forwarding. Packages can opt in
  with `aomi-sdk` feature `svm-idl` and call `svm::Instruction::decode`.
  `aomi_idl::accounts` and `aomi_idl::events` add stateless account and binary
  event decoding, and `Message::wire_instructions` resolves the original body
  with caller-supplied lookup tables.

- EVM `[contracts]` checks accept lists such as `mode = [1, 2]`, tuple fields
  such as `"arg.field"`, and `"$nonzero"` on scalar values. `"$wallet"` also
  matches a left-padded `bytes32` recipient. `warn.<fn>` reports mismatches
  without blocking. Solana keeps its existing scalar `"$wallet"` and
  `token_owner` checks. Existing compiled single-value blocking checks
  keep their serialized form.
- `[onchain.<label>]`: `name` (at most 32 characters), `icon` (a monochrome SVG, checked as the
  package icon), `interface` (a shared or renamed `.json` ABI or IDL in the package; default
  `abi/<label>.json`, `idl/<label>.json` on Solana) and `token` (`"aomi/tokens"` for a token
  Aomi's registry names, or `{ symbol, name, decimals, icon?, underlying?, tags? }` for the
  package's own; decimals one number or per chain; `tags` from `aomi_spec::TOKEN_TAGS`:
  `usd-stable`, `policy`, `wrapped`, `bridged`).
- `[package] onchain = "onchain.toml"`: more `[onchain]` sections in a file of the same schema,
  merged; a label in both is refused. The release row's manifest holds the merged sections.
- `[tools.<name>] icon`.
- Token checks: `TokenRegistry::of(<aomi/tokens descriptor>)`, `Descriptor::check_tokens`,
  `Bundle::check_tokens`; `Bundle::check` takes the registry (`aomi-build-core check --tokens`).
  Under 1.1 no two `[onchain]` labels share an address.
- Icons: every 1.1 icon is static SVG shapes (an element and attribute allowlist); token icons
  at most 8 KB. The envelope's `onchain.icons` binds each contract and token icon's sha256.
- A new release holds every Solana write's argument types to resolving, whatever the engine.

### Changed

- `aomi_sandbox::SERVED = ["1.1.0"]`; the WIT package is `aomi:package@1.1.0`.
- A 1.1 key needs an engine no 1.0 host could run (`^1.0.1` is refused too).
- `Descriptor::review(label, chain, data, value, wallet)` and `review_ix(label, accounts, data,
  wallet)` return the decoded call only (no heading, no package name, no lookup); a Solana
  instruction whose arguments do not decode shows their raw bytes.
- 1.0's write titles (`[onchain.<label>.title]`) still pack into `descriptor.json` as written where
  a 1.0 host could run the package, so a 1.0 package repacks to the same descriptor and its stored
  rows load; nothing reads them. Under 1.1 they are refused.
- `pack` refuses a member whose real path (symlinked parent directories included) leaves the package.
- `descriptor.json` carries `name`, `icon` and `token` when set.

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
