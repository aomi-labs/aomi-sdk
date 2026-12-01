# aomi-build-core

The hidden binary behind `aomi build` (`@aomi-labs/cli`; npm ships it as
`@aomi-labs/build-core-<platform>`). It packs and checks packages with `aomi-spec`, the rules the
server publishes with, and runs the component in `aomi-sandbox`.

Commands: `check`, `pack`, `manifest`, `init`, `new package|agent`, `tool add`, `onchain add`,
`gen`, `doctor`. Every command prints one JSON object on stdout; a refusal prints
`{"error":{"code","message"}}` and exits 1.

Local checks use the public evaluator ids (`aomi_spec::guards::EvaluatorIds`): the checks that
need Aomi's built-in guard rows run when the package is published.

```sh
cargo build -p aomi-build-core --release   # target/release/aomi-build-core
AOMI_BUILD_CORE=$PWD/target/release/aomi-build-core aomi build check
```
