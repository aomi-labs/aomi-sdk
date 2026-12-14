# Aomi SDK

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](./LICENSE)
[![CI](https://github.com/aomi-labs/aomi-sdk/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/aomi-labs/aomi-sdk/actions/workflows/ci.yml)

The guest SDK for Aomi packages, the rules and runtime that judge them, and
the `aomi-openapi` CLI. A package is a
`wasm32-wasip2` component that implements the `aomi:package@1.2.0` world; the
Aomi runtime loads it, calls its tools and enforces the capabilities its
`aomi.yaml` declares. Start with [`sdk/README.md`](./sdk/README.md).

## What lives here

- `sdk`: the `aomi-sdk` crate (the `Tool` trait, `package!`, `http`, `secrets`, `testing`) and its WIT in `sdk/wit`
- `openapi`: the `aomi-openapi` CLI, which generates clients and tools from OpenAPI specs. See [`docs/aomi-openapi.md`](./docs/aomi-openapi.md)
- `spec`, `sandbox`, `idl`: `aomi-spec` (the rules a package is judged by), `aomi-sandbox` (the runtime that runs it) and `aomi-idl`
- `build-core`: `aomi-build-core`, the binary behind `aomi build` (check, test, pack, contracts add, doctor)
- `macros`: the contract types `aomi_sdk::package!` generates from a package's `contracts` descriptor
- `sdk/examples/hello-reader`, `sdk/examples/keyed-header`: example packages
- `examples/`: the projects the Build docs embed (`evm-lend`, `solana-stake`, `agent-project`); `scripts/examples.sh` checks them as CI does. See [`examples/README.md`](./examples/README.md)
- `progenitor-impl`, `progenitor-client`: the OpenAPI client generator and its runtime
- `docs/`: [`repo-structure.md`](./docs/repo-structure.md) (package layout) and [`aomi-openapi.md`](./docs/aomi-openapi.md)

The runtime and loader are not in this repository.

## Build a package

The `aomi` CLI (npm) runs the loop; the [aomi-package guide](https://github.com/aomi-labs/product-mono/tree/main/.agents/skills/aomi-package) walks a coding agent through it.

```bash
npm install -g @aomi-labs/cli@2.0.1   # or @next; npm's `latest` is still 0.2.0, which has no `aomi build`
rustup target add wasm32-wasip2       # Rust packages; aomi-sdk 8 needs Rust 1.98
```

aomi-sdk 8 is not on crates.io yet (the newest there is 7.0.0), so a package
outside this repository pins a git revision of it; see
[`sdk/README.md`](./sdk/README.md#a-package).

```bash
aomi build init my-project --publisher my-org   # root aomi.yaml, aomi.schema.json, packages/my-project/aomi.yaml
cd my-project
aomi build contracts add pool 0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2 --chain ethereum --package my-project
aomi build tool add price --package my-project   # only when text is not enough
aomi build gen --package my-project              # typed calls through aomi_sdk::package!
aomi build doctor && aomi build test             # test: each fixtures/<case>.json in the sandbox
aomi build publish --promote
```

`aomi build test` runs every `fixtures/<case>.json` of a package on its built
component in the real sandbox (`aomi-build-core test`). Test tools natively with `aomi_sdk::testing`: with feature `testing`,
`aomi_sdk::testing::run_fixture!("fixtures/<case>.json")` runs a recorded
fixture case under `cargo test` (see [`sdk/README.md`](./sdk/README.md#fixture-cases));
the examples show the pattern.
