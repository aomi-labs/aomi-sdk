# aomi-spec

The rules Aomi judges a package by. The server (the Manager at publish, the runtime when it
opens a release) and `aomi build` (through `aomi-build-core`) run this same code.

- `guards`: the guard rule language. `Envelope` (what a release may reach, hashed into its
  identity), `PackageGuards` (what `[contracts]` compiles to, with a `guards.json`'s
  tables, writes, instructions, spenders), the EVM and Solana rows, and their checks.
  Evaluating a transaction against them is the host's.
- `tool_schema`: the tool parameter schema grammar model providers accept.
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

A package's checks and guards are its own. One rule needs Aomi's built-in rows: a check on a token
the catalogue knows would refuse everyone's transfers of it. It asks a `guards::Catalogue`:

- the server passes its own catalogue, with every row;
- a local build passes `guards::LocalCatalogue`, which has none: the rule runs at publish.

Without default features the crate holds only the rule language, tool-schema rules and
vocabulary, and pulls no wasmtime.
