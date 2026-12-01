# aomi-spec

The rules Aomi judges a package by. The server (the Manager at publish, the runtime when it
opens a release) and `aomi build` (through `aomi-build-core`) run this same code.

- `guards`: the guard rule language. `Envelope` (what a release may reach, hashed into its
  identity), `PackageGuards` (a `guards.json`, or what `[onchain]` compiles to: evaluators,
  tables, writes, instructions, spenders), the EVM and Solana rows, and their checks.
  Evaluating a transaction against them is the host's.
- `tool_schema`: the tool parameter schema grammar model providers accept.
- `vocabulary`: the chain and tag words an `aomi.toml` may use.
- Default feature `release`: the package and root `aomi.toml` validators, the deterministic
  bundle (`Bundle::pack`, `Bundle::open`), the release check (`Bundle::check`, which loads the
  component in `aomi-sandbox`) and `[onchain]` descriptors.

## The built-in catalogue

A few checks need Aomi's built-in guard rows: deployments added to a builtin evaluator, checks
on tokens the catalogue knows, and `verify` coverage. They ask a `guards::Catalogue`:

- the server passes its own catalogue, with every row;
- a local build passes `guards::EvaluatorIds`, which knows the evaluator ids only
  (`src/guards/evaluators.json`, versioned; a host test fails when the server's list differs).
  Its row checks pass locally and run at publish.

Without default features the crate holds only the rule language, tool-schema rules and
vocabulary, and pulls no wasmtime.
