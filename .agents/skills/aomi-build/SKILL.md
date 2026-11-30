---
name: aomi-build
description: Build, check and publish an Aomi package or agent with the `aomi build` commands. Use when asked to support a protocol or API in Aomi, scaffold a package, add a contract (ABI or IDL), add a tool, write [onchain] money checks, fix `aomi build doctor` findings, or publish, promote or roll back a release.
---

# aomi-build

A package is a folder with `aomi.toml`: skills (`skills/*.md`, the model's
instructions), optional `[onchain.<label>]` contract facts with their ABI or
IDL, and optional Rust tools in `src/` (built to a `wasm32-wasip2`
component). No `src/` means a text-only package with no tools. A
project root `aomi.toml` lists packages and agents under one publisher.

## The loop

Run from the project root unless a step says `--package`.

1. `aomi build init <dir> --publisher <slug>`: the root, `aomi.schema.json`
   and the first package. More: `aomi build new package <name>`,
   `aomi build new agent <name>`. Each package `aomi.toml` starts with
   `#:schema`, so Taplo flags a wrong key as you type.
2. Write the skill: when to use the package, the steps, the rules. Name
   contracts by label (`pool`) and the person's address as `wallet`; never
   paste addresses into the text.
3. `aomi build contracts add <label> <address> --chain <id> --package <dir>`
   fetches the ABI from Aomi's registry (`<program id>` with no `--chain` on
   Solana), or `--file <abi.json> --address <chain>=<address>`. It writes the
   trimmed interface and an `[onchain.<label>]` stub with proposed `write`
   and `check` lines as comments: uncomment only what the package stages
   and the checks you confirmed against the protocol's docs.
   - `check.<fn>` keys an argument (or account) to `"$wallet"`, `"$<label>"`
     or an exact value. Guards check money only: targets, recipients,
     spenders, native value. Routers that `check` cannot cover name a
     builtin with `verify = "builtin/evm/<id>"`.
4. Text is enough for most protocols: the model stages calls with the core
   tools. Add a tool only for an off-chain API, data shaping, or calldata
   the model would get wrong: `aomi build tool add <name> --package <dir>`,
   then `aomi build gen --package <dir>` and `aomi_sdk::onchain!()` in
   `src/lib.rs` for typed calls (`pool::supplyCall { .. }.abi_encode()`).
5. `aomi build doctor` runs the server's publish checks without building
   and names stale `generated/` files. Fix every error; read every warning.
6. `aomi build test` runs each package's `cargo test`, builds it, then packs
   and checks the bundle as publish will. `aomi build pack --out <dir>`
   keeps the bundles.
7. `aomi build publish [--package <name>] [--agent <name>] [--promote]`
   with a builder key (`AOMI_BUILDER_KEY` or `--key-file`). Then
   `aomi build releases <package|agent> <name>`,
   `aomi build promote <kind> <name> <number>` and
   `aomi build rollback <kind> <name> <number>` (always an explicit
   release). Private packages: `aomi build codes create <package>`.

## Rules

- One word, one meaning: agent, package, tool, skill. A release is immutable.
- Names are `[a-z0-9-]`; descriptions are one sentence that starts with a
  verb and names the chains.
- Declare `[package] chains` (or let `[onchain]` address keys imply them)
  and `tags` from the fixed list; publish refuses unknown words.
- Never weaken a `check` to make a stage pass: fix the call instead.
- Doctor in CI is not set up yet; run it before every publish.
- `aomi build publish` runs the build scripts of a package's dependencies with
  the builder key in the environment. Use a builder key that can only publish
  and promote that publisher's packages, keep it in CI secrets, and pin and
  review dependencies: their build scripts can read the environment.
