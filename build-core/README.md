# aomi-build-core

The hidden binary behind `aomi build` (`@aomi-labs/cli`; npm ships it as
`@aomi-labs/build-core-<platform>`). It packs and checks packages with `aomi-spec`, the rules the
server publishes with, and runs the component in `aomi-sandbox`.

Commands: `check`, `test`, `pack`, `manifest`, `init`, `new package|agent`, `tool add`,
`onchain add`, `gen`, `doctor`. Every command prints one JSON object on stdout; a refusal prints
`{"error":{"code","message"}}` and exits 1.

`test <folder> [--wasm <component>] [--case <stem>]…` packs and checks the package as `check`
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
{"package":"hello-reader","digest":"…","passed":3,"failed":0,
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
cargo build -p aomi-build-core --release   # target/release/aomi-build-core
AOMI_BUILD_CORE=$PWD/target/release/aomi-build-core aomi build check
```
