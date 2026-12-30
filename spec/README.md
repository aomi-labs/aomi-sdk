# aomi-spec

The rules Aomi judges a package by. The server (the Manager at publish, the runtime when it
opens a release) and `aomi build` (through `aomi-build-core`) run this same code.

- `guards`: the guard rule language. `Envelope` (what a release may reach, hashed into its
  identity), `PackageGuards` (what `[contracts]` compiles to, with a `guards.json`'s evaluators,
  tables, writes, instructions, spenders), the EVM and Solana rows, and their checks.
  Evaluating a transaction against them is the host's.
- `tool_schema`: the tool parameter schema grammar model providers accept.
- `split_tool_schema(schema) -> (arguments, Option<output>)`: takes a tool's output schema out of the
  schema `describe()` reports (`OUTPUT_SCHEMA_KEY`, `x-aomi-output`). `output_schema_error` is the rule
  that an output schema states a structure. A stored `Tool` has them apart already, as `schema` and
  `output_schema` (`None` for a component built before output schemas).
- `vocabulary`: the chain and tag words an `aomi.yaml` may use.
- Default feature `release`: the package and project root `aomi.yaml` validators, the deterministic
  bundle (`Bundle::pack`, `Bundle::open`), the release check (`Bundle::check`, which loads the
  component in `aomi-sandbox`) and `[contracts]` descriptors.

## Chain scope

Package and agent `chains` accept vocabulary names such as `base` and `solana`.
Use `evm:*` for all EVM chains the host serves and `svm:*` for all Solana chains it
serves. Existing files and releases may also use `evm` and `svm`. Library and Build
can use `vocabulary::chain_label` to display either spelling.

A package that omits `chains` takes the chain names of its `[contracts]` addresses.
With no addresses it is chain-neutral. Addresses always use concrete names.
Transaction permissions still take families, for example `transactions = ["svm"]`.

An agent that omits `chains` takes the union from its selected packages and defaults,
including those inherited through `extends`, after tag expansion, exclusions and
version resolution. A wildcard absorbs names in its family. For example, `base`,
`evm:*` and `solana` yield `["evm:*", "solana"]`. The union is sorted and an empty
union enables no chains. Explicit agent chains take precedence. Wallet families come
from the resulting chains. Doctor suggests removing any old `wallet_rules.families`.

## The built-in catalogue

A few checks need Aomi's built-in guard rows: deployments added to a builtin evaluator, checks
on tokens the catalogue knows, and `verify` coverage. They ask a `guards::Catalogue`:

- the server passes its own catalogue, with every row;
- a local build passes `guards::EvaluatorIds`, which knows the evaluator ids only
  (`src/guards/evaluators.json`, versioned; a host test fails when the server's list differs).
  Its row checks pass locally and run at publish.

Without default features the crate holds only the rule language, tool-schema rules and
vocabulary, and pulls no wasmtime.
