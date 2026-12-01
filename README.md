# Aomi SDK

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](./LICENSE)
[![CI](https://github.com/aomi-labs/aomi-sdk/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/aomi-labs/aomi-sdk/actions/workflows/ci.yml)

The guest SDK for Aomi packages and the `aomi-openapi` CLI. A package is a
`wasm32-wasip2` component that implements the `aomi:package@1.0.0` world; the
Aomi runtime loads it, calls its tools and enforces the capabilities its
`aomi.toml` declares. Start with [`sdk/README.md`](./sdk/README.md).

## What lives here

- `sdk`: the `aomi-sdk` crate (the `Tool` trait, `package!`, `http`, `secrets`, `testing`) and its WIT in `sdk/wit`
- `sdk/bin/openapi`: the `aomi-openapi` CLI, which generates clients and tools from OpenAPI specs. See [`docs/aomi-openapi.md`](./docs/aomi-openapi.md)
- `macros`: `aomi_sdk::onchain!()`, typed calls from a package's `[onchain]` descriptor
- `sdk/examples/hello-reader`, `sdk/examples/keyed-header`: example packages
- `progenitor-impl`, `progenitor-client`: the OpenAPI client generator and its runtime
- `docs/`: [`repo-structure.md`](./docs/repo-structure.md) (package layout) and [`aomi-openapi.md`](./docs/aomi-openapi.md)

The runtime and loader are not in this repository.

## Build a package

The `aomi` CLI (npm) runs the loop; the `aomi-build` agent skill in
`.agents/skills/aomi-build` walks a coding agent through it.

```bash
aomi build init my-project --publisher my-org   # root aomi.toml, aomi.schema.json, packages/my-project
cd my-project
aomi build contracts add pool 0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2 --chain 1 --package packages/my-project
aomi build tool add price --package packages/my-project   # only when text is not enough
aomi build gen --package packages/my-project              # typed calls: aomi_sdk::onchain!()
aomi build doctor && aomi build test
aomi build publish --promote
```

Test tools natively with `aomi_sdk::testing`: with feature `testing`,
`aomi_sdk::testing::run_fixture!("fixtures/<case>.json")` runs a recorded
fixture case under `cargo test` (see [`sdk/README.md`](./sdk/README.md#fixture-cases));
the examples show the pattern.
