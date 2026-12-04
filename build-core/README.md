# aomi-build-core

The hidden binary behind `aomi build` (`@aomi-labs/cli`; npm ships it as
`@aomi-labs/build-core-<platform>`). It packs and checks packages with `aomi-spec`, the rules the
server publishes with, and runs the component in `aomi-sandbox`.

Commands: `check`, `test`, `pack`, `manifest`, `init`, `new package|agent`, `tool add`,
`onchain add`, `gen`, `doctor`. Every command prints one JSON object on stdout; a refusal prints
`{"error":{"code","message"}}` and exits 1.

**Versions and provenance** (`sdk/wit/CONTRACT.md` §8, §14). Every package's `aomi.toml` says
`version = "1.4.0"` (semver) and `engine = "^1.0"` (the `aomi:package` versions it works with);
`init` and `new package` write `version = "0.1.0"` and `engine = "^1.0"`. `pack`, `check` and
`test` read the `aomi:package/*@x.y.z` interfaces the component imports and refuse any outside
`engine` (`engine_mismatch`) or newer than this binary's sandbox serves (`engine_unsupported`).
`pack` adds `provenance.json` to the bundle:

```json
{"build_core":"8.0.0","build_core_rev":"36f7305…","bundle_format":1,
 "interfaces":["aomi:package/chain@1.1.0","aomi:package/types@1.1.0"],"sdk":"8.0.0"}
```

`sdk` is the version `aomi_sdk::package!` marked the component with (absent for a text-only
package or a component built before the mark); `build_core_rev` is `AOMI_BUILD_CORE_REV` at this
binary's build time, when set. `check` holds a bundle's `provenance.json` to its component
(`provenance_invalid`) and prints `{"release": …, "untitled": […], "coverage": "…"}`: the release with `version`,
`engine`, `contract` and `provenance`, and what a person would see without a title (each model
tool without `[tools.<name>] title`, each `[onchain]` write without one, each read a skill names
without one; `sdk/wit/CONTRACT.md` §17), with `coverage` the same as one line to print in text
mode: `all titled` or `no title: <entries>`. Token entries need the `aomi/tokens` registry:
`aomi build` fetches it from the Build API; offline, pass `--tokens <folder or bundle>`, which
must list at least one token deployment. A maintainer of `aomi/tokens` checks a candidate
registry against itself, as publish does (the server exempts `aomi/tokens` by publisher):
`check <registry> --tokens <registry>`; checked against the live registry, a changed row is
refused. Coverage counts every tool the component lists, so a Rust package (a `Cargo.toml`)
needs its component: `check`, `pack` and `test` refuse a Rust folder without `--wasm` or
`package.wasm` (`component_missing`) rather than pack it text-only. `doctor` warns about the untitled writes and reads; `pack` prints `package`, `version`, `engine`, `digest`, `size` and `provenance`;
the `test` report carries `version`, `engine` and `provenance` too. A bundle with `world = 1` or
`contract = 1` (stored before versioning) still opens; packing and checking refuse both.

`test <folder> [--wasm <component>] [--case <stem>]… [--tokens <path>]` packs and checks the package as `check`
does, then runs each `fixtures/<case>.json` (the format in `aomi_sdk::fixture`; a file without
`tool` and `expect` is not a case) on the component in the sandbox. During the initial package check, guest HTTP requests are refused before DNS,
including when the package has zero cases. During each case, HTTP goes to a local mock
answering from the case's exchanges (the sandbox's `test-resolve`, enabled in this binary only);
chain reads and simulations are answered from its recorded replies; the verdict is
`aomi_sdk::fixture::verdict`, as in `aomi_sdk::testing`. The transactions a `prepared` outcome
stages are checked against the package's own `[onchain]` rows. For Solana instructions,
set the fixture's `svm_cluster` to the wallet's active cluster. Omitting it gives the leg a
`host` result. The report:

```json
{"package":"hello-reader","digest":"…","version":"1.0.0","engine":"^1.0","provenance":{…},"passed":3,"failed":0,
 "cases":[{"case":"price","result":"pass"},
          {"case":"swap","result":"pass","legs":[{"tx":0,"stage":"evm-stage-tx","result":"pass","rule":"local/x/router"}]}],
 "host_checks":{"publish":["…"],"stage":["…"]}}
```

A leg is `pass` (a package row covers it and its checks hold), `fail` (the host would find
against it: an argument check, native value on a non-payable write, calldata that is short or
not canonical, a Solana signer that is not the wallet) or `host` (decided by Aomi's built-in rows
or chain state, when staged; `notes` say what). A failed case (or leg) adds
`"error":{"code":"fixtures_failed","message":"1 of 3 cases failed: price"}` to the same object
and exits 1; a case's `message` is the strict mismatch.

Local checks use the public evaluator ids (`aomi_spec::guards::EvaluatorIds`): the checks that
need Aomi's built-in guard rows run when the package is published.

```sh
AOMI_BUILD_CORE_REV=$(git rev-parse HEAD) cargo build -p aomi-build-core --release   # target/release/aomi-build-core
AOMI_BUILD_CORE=$PWD/target/release/aomi-build-core aomi build check
```
