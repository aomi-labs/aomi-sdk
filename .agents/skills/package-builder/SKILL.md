---
name: package-builder
description: Build, check and publish an Aomi package or agent with the `aomi build` commands. Use when asked to support a protocol or API in Aomi, scaffold a package, add a contract (ABI or IDL), add a tool, write [onchain] money checks, write titles, names and tokens for display, fix `aomi build doctor` findings, or publish, promote or roll back a release.
---

# package-builder

A package is a folder with `aomi.toml`: skills (`skills/*.md`, the model's
instructions), optional `[onchain.<label>]` contract facts with their ABI or
IDL, and optional Rust tools in `src/` (built to a `wasm32-wasip2`
component). No `src/` means a text-only package with no tools. A
project root `aomi.toml` lists packages and agents under one publisher.

## Setup

- CLI: `npm install -g @aomi-labs/cli@2.0.1` (or `@next`). npm's `latest`
  tag is still 0.2.0, which has no `aomi build`; check with `aomi --version`.
- Rust packages: Rust 1.98 or newer and `rustup target add wasm32-wasip2`.
- aomi-sdk 8 is not on crates.io (the newest there is 7.0.0), so
  `aomi-sdk = "8"` does not resolve. Pin the revision Aomi's runtime and
  packages use:
  `aomi-sdk = { git = "https://github.com/aomi-labs/aomi-sdk", rev = "6bbd16f855dca1c257696fed220833951246138d" }`
  (`features = ["evm"]` for typed EVM calls, `["svm"]` for Solana; the same
  line with `features = ["testing"]` under `[dev-dependencies]`). A
  `Cargo.toml` written by an older `aomi build tool add` says
  `aomi-sdk = "8"`: replace it.
- Builder key: aomi.build → Keys → "Publish and promote", exported as
  `AOMI_BUILDER_KEY` (or `--key-file`). The CLI talks to
  `https://aomi.build`; for staging set
  `AOMI_BUILD_URL=https://staging.aomi.build`. `aomi build whoami` shows
  the identity the key belongs to.
- The publisher is not chosen: it is your GitHub login, lowercased (or
  `builder-<id>` when that is taken or reserved). Use it as `--publisher`.

## The loop

Run from the project root. `--package <name>` names a package of the root
`[[packages]]` (default: the package of the current folder).

1. `aomi build init <dir> --publisher <slug>`: the root, `aomi.schema.json`
   and the first package. More: `aomi build new package <name>`,
   `aomi build new agent <name>`. Each package `aomi.toml` starts with
   `#:schema`, so Taplo flags a wrong key as you type, and says
   `version = "0.1.0"` (the package's semver; bump it for every publish,
   the same version cannot be published twice; a tool rename or removal is
   a major bump) and `engine = "^1.0"` (the `aomi:package` versions it
   works with). `world = 1` and `contract = 1` are the old names: replace
   them with `version` and `engine`. Agents may pin packages by range,
   `packages = ["alice/price@^1.4"]`; without one they get `^<major>` of
   the live release at agent publish.
2. Write the skill: when to use the package, the steps, the rules. Name
   contracts by label (`pool`) and the person's address as `wallet`; never
   paste addresses into the text.
3. `aomi build onchain add <label> <address> --chain <chain> --package <name>`
   (`--chain` takes a word such as `base` or an EVM id such as `8453`)
   fetches the ABI from Aomi's registry (`<program id>` with no `--chain` on
   Solana), or `--file <abi.json> --address <chain>=<address>`. It writes the
   trimmed interface and an `[onchain.<label>]` stub with proposed `write`
   and `check` lines as comments: uncomment only what the package stages
   and the checks you confirmed against the protocol's docs.
   - On EVM, `check.<fn>` checks an argument or tuple field (`"arg.field"`).
     Use `"$wallet"`, `"$<label>"`, `"$nonzero"` on a scalar, an exact value,
     or a list of alternatives such as `mode = [1, 2]`. Every array item
     must match. `"$wallet"` also matches a left-padded `bytes32` recipient.
     `warn.<fn>` uses the same syntax and reports mismatches without blocking.
   - On Solana, `check.<fn>` supports `"$wallet"` and
     `{ token_owner = "$wallet" }` on accounts. The `wallet` and `nonzero`
     labels are reserved on both chains.
   - Routers that `check` cannot cover name a builtin with
     `verify = "builtin/evm/<id>"`.
4. Text is enough for most protocols: the model stages calls with the core
   tools. Add a tool only for an off-chain API, data shaping, or calldata
   the model would get wrong: `aomi build tool add <name> --package <pkg>`,
   then `aomi build gen --package <pkg>` and `aomi_sdk::onchain!()` in
   `src/lib.rs` to embed the descriptor. On Solana, read program addresses from
   `<label>::ADDRESS` and enable `svm` for transaction decoding. EVM
   interfaces need the SDK’s `evm` feature for typed calls such as
   `pool::supplyCall { .. }.abi_encode()`.
5. `aomi build doctor` runs the server's publish checks without building
   and names stale `generated/` files. Fix every error; read every warning.
6. `aomi build test` builds each package, packs and checks the bundle as
   publish will, then runs every `fixtures/<case>.json` on the built
   component in the real sandbox: recorded HTTP replies, chain reads and
   simulations, strict matching (an unrecorded request or an unused reply
   fails the case). Both runners enforce `[capabilities]` for transaction
   families and signatures. Staged transactions are checked against the package's
   own `[onchain]` rows; checks that need Aomi's built-in rows run at
   publish or when staged (the report lists them). Tool logic also runs
   natively under `cargo test` with `aomi_sdk::testing::run_fixtures!`.
   `aomi build pack --out <dir>` keeps the bundles.
7. Titles (`sdk/wit/CONTRACT.md` §17; needs `engine = "^1.1"`): every
   model tool, every `[onchain]` write and every read a skill names gets a
   title a person sees in the trace. `aomi build pack --package <name> --out
   dist`, then `aomi build check dist/<name>.tar --json` lists the gaps in
   `untitled` (doctor warns about writes and reads); done when `untitled` is
   `[]`.
   - `[onchain.<label>.title] supply = "Supply {amount} {asset}"`, reads too
     (`getReserveData = "Check {asset} reserve"`; Solana: account types). One
     line starting with a letter or digit, at most 48 wide: characters, each
     placeholder counted as 6 (`Swap {amount_in} {token_in} for {token_out}`
     is 29).
   - Placeholders name interface values: inputs by name (tuple members
     `{params.loanToken}`, Solana accounts too), `{result.<output>}` on reads
     and data tools only, `{x.name}` for a vouched token's full name,
     `{chain}`. An address shows as wallet, vouched token, named contract or
     short address; an integer only when `[onchain.<label>.amounts] amount =
     "asset"` (or `"native"`) binds it to a token's decimals. Strings, bools,
     unbound integers and names two arguments share are refused. Array
     elements bind element by element: `"amounts[]" = "coins[]"`, or with
     `tokens = ["dai", "usdc", "usdt"]` on the contract `"amounts[]" =
     "tokens[]"` and `dx = "tokens[i]"` (Curve); `"swaps[].fromAmount" =
     "swaps[].sendingAssetId"` (LI.FI). Each non-zero element is a chip (of no
     token when the arrays differ in length at run time); fixed lengths must
     match. `tokens[..]` is the list only when no argument, account or
     output is called `tokens`; the list's order is checked at approval. A
     title whose values do not resolve (an amount whose token value is missing or blank
     included) is not shown, so don't count on it. Bind no amount whose
     token's decimals do not give the quantity (Scaled UI Amount or
     interest-bearing Token-2022 mints, multiplier share tokens, arbitrary
     mints): title the token only.
   - Name contracts (`name = "Aave pool"`, one label per address), mark plain
     Solana accounts `account = true`, tokens `token = "aomi/tokens"` (shared
     ones, from Aomi's `aomi/tokens` registry package; ask Aomi to add a
     missing one; with token entries `aomi build check` reads the live
     registry from Build with the builder key, or `--tokens <aomi/tokens folder>`) or `token = { symbol, name, decimals, icon }`
     (the protocol's own; ASCII symbol, neither symbol nor name reading as a
     registry ticker, name or native coin). Icons: monochrome static SVG
     shapes (`mask`/`clip-path` only `url(#id)`), token icons at most 8 KB;
     a faithful monochrome mark, never an invented glyph. Approval covers
     contract and token entries and icon bytes. Long lists go in `[package] onchain =
     "onchain.toml"` (same schema).
   - Tools: `[tools.<name>] title`, typed by `#[aomi(chain|token = "x"|amount = "x"|wallet)]`
     under `#[aomi_sdk::fields]`; `{result.<field>}` needs `Tool::result_schema`
     and no `writes = true`. Amounts are strings (`"0.46"`) or integers, never
     floats. With two chain fields, every token names its chain.
8. `aomi build publish [--package <name>] [--agent <name>] [--promote]`
   with a builder key (`AOMI_BUILDER_KEY` or `--key-file`). Then
   `aomi build releases <package|agent> <name>`,
   `aomi build promote <kind> <name> <number>` (rolling back is promoting
   an earlier release; always an explicit number).
8. A new package is live but unlisted, and unverified until Aomi reviews
   it. To try it: `aomi build codes create <package>` (the code is shown
   once), then the tester runs `aomi library activate`, which asks for the
   code. Activation alone leaves an unverified package added but off: the
   command offers to turn it on, or run `aomi library on <publisher>/<package>`
   (`--yes` skips the confirmation). An Aomi operator then reviews
   the release's capability envelope (network hosts, secret slots,
   transaction families, signature domains, guards) and lists it. Later
   releases with the same or a narrower envelope stay verified; a wider
   one waits for review again, so keep the envelope stable.
9. CI: call `aomi-labs/aomi/.github/workflows/publish-packages.yml@main`
   with secret `AOMI_BUILDER_KEY` (inputs `root`, `promote`,
   `cli-version`, `build-url`). Aomi never compiles your source: it
   re-packs and checks the bundle you upload.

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
