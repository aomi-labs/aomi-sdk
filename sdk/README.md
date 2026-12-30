# aomi-sdk

The guest SDK for Aomi packages. A package is a WebAssembly component for the
`aomi:package@2.4.0` world (major 2, `aomi_sdk::WORLD`; WIT in [`wit/`](wit), the
contract and its version rules in [`wit/CONTRACT.md`](wit/CONTRACT.md)), built for
`wasm32-wasip2`. A package's `aomi.yaml` names its own `version` and the `engine` range of
`aomi:package` versions it works with. The backend runs each call on a fresh sandboxed
instance.

## A package

A package crate is a `cdylib` with an `aomi.yaml` beside its `Cargo.toml`:

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
aomi-sdk = { git = "https://github.com/aomi-labs/aomi-sdk", rev = "3f0b8e7e96875a307834d8c6262609c30377d669" }
schemars = "1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

For new projects, keep the git revision written by `aomi build tool add`.
Add `features = ["evm"]` for typed EVM calls and position readers or `["svm"]` for Solana.

```rust
use std::collections::BTreeMap;
use aomi_sdk::{Ctx, Outcome, Result, Tool, http, output_schema};

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct PriceArgs { coins: Vec<String> }

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct Prices { coins: BTreeMap<String, Coin> }

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct Coin { symbol: String, price: f64 }

pub struct Price;                          // exposed as `<package>_price`
impl Tool for Price {
    const NAME: &'static str = "price";
    const DESCRIPTION: &'static str = "Current USD price of coins.";
    type Args = PriceArgs;                 // AUDIENCE / CONTINUATION default to Model / false
    fn output_schema() -> serde_json::Value { output_schema::<Prices>() }
    async fn run(args: PriceArgs, _ctx: &Ctx) -> Result<Outcome> {
        let url = format!("https://coins.llama.fi/prices/current/{}", args.coins.join(","));
        let prices: Prices = http::get(url).send().await?.json()?;
        Ok(Outcome::data(prices))
    }
}

aomi_sdk::package!(Price);
```

`aomi.yaml` declares identity, contracts, tokens, calls and permissions (secret
slots, allowed hosts); tools and position readers come from code, listed in one
`package!`, which also brings in the contract types. A 1.x `aomi.toml` converts
with `aomi build migrate`. See the two examples:

- [`examples/hello-reader`](examples/hello-reader): a keyless reader.
- [`examples/keyed-header`](examples/keyed-header): a builder key the host
  injects as the `x-api-key` header; the package checks `secrets::has` and
  returns the reply's evidence `record()`.

## Service accounts

A wallet declaration identifies the tools allowed to request setup. Each
key starts in Ask. The host chooses the owner and key generation.
`Ctx::managed_wallet` accepts a service account reference and public options.
Its binding includes opaque public attributes and a sequence. Only a
reviewed release may register a `Service` alongside its tools in `package!`.
The handler is absent from tool discovery. The signing host separately
invokes it to verify a proposal, reconstruct a review, and resolve receipts.
The service request import never returns signing material. List the exact
service endpoints in `wallet.hosts`. They must be a subset of `permissions.http`.
Omitting the list denies service transport, even when a tool can read public
data. Changing the release requires operator approval. Set `wallet.portfolio` to expose
read-only account discovery without requiring an active delegation.

## The surface

| Item | What it does |
|---|---|
| `Tool` | `NAME`, `DESCRIPTION`, `type Args` (schema from schemars), `AUDIENCE` (a `ToolAudience`: `Model` or `Direct`), `CONTINUATION`, `fn output_schema()`, `async fn run(args, &Ctx)` |
| `output_schema::<T>()` | the JSON Schema of `T` as serde serializes it, for `Tool::output_schema`; below |
| `package!(A, B, …)` | exports `describe` and `call-tool`; dispatches by short name and runs the tool to completion |
| `Ctx` | call id, thread id, account id, agent id, wallets, chains, `public`; `ctx.wallet(Family::Evm)`, `ctx.continuation::<T>()` |
| `Outcome::data(json).image(Image::png(bytes).caption(..))` | JSON for the model, up to two images |
| `Outcome::stage(summary).tx(StageTx::evm(args).evidence(n)).then(tool, note, &state)` | transactions for the core staging lanes (`evm`, `svm_ix`, `svm_tx`); `then` names the continuation tool for the last added transaction |
| `Outcome::sign(summary, SignRequest::typed_data(..))`<br>`.then(tool, note, &state)` | one signature request and the continuation tool; state at most 16 KiB |
| `err(code, message)`, `Result` | a package error; the model sees `[code] message` |
| `http::{get, post, put, patch, delete}` | `.query/.header/.json/.body`, `.send().await`; `Response::{status, headers, bytes, text, json, record}` |
| `secrets::{has, hmac_sha256, reveal}` | slots from `aomi.yaml` `permissions.secrets`; values stay in the host unless `reveal = true` |
| `chain::evm(id)` | `call`, `balance`, `code`, `nonce`, `block_number`, `receipt`, `transaction`, `read`, `.at(View)`; feature `evm`: `.provider()`, an alloy `RootProvider` over the same reads (a "pending" block argument reads as "latest"; alloy crates re-exported as `aomi_sdk::alloy`) |
| `package!(..)` contract types | a module per `contracts.<label>` from `generated/descriptor.json` (`aomi build gen`): `ADDRESS` by chain, plus typed EVM calls with feature `evm`, `pool::supplyCall { .. }.abi_encode()` |
| `portfolio::{Portfolio, ReadCtx, Batch, Vault, Lending, ..}` | position readers (feature `evm`): `confirm`, `read`, typed batches sent as one Multicall3 call (one counted read) |
| `chain::svm(cluster)` | `account`, `balance`, `token_accounts`, `signatures`, `transaction`, `read` |
| `simulation::run(&Request)` | `Request::new(chain_id, from)` with `prefix` (staged ids), `calls` and `reads`; returns a `Report` (block, per-call status, return data, gas, logs; per-read bytes). Serde with `0x` hex bytes |
| `svm::Transaction::from_base64(..)` (feature `svm`) | checked legacy/v0/v1 decode. `message.resolve(&chain::svm(cluster))` reads lookup tables with `getAccountInfo` and returns `Instruction`s that serialize as `svm_stage_ix` entries |
| `svm::Instruction::decode(&schemas)` (feature `svm-idl`) | decode one resolved instruction against canonical `ProgramSchema` layouts (imported from Anchor/Shank/Native IDLs or JSON) |
| `log::emit(Level, msg)` | to the backend's log, tagged with the package and call |
| `Outcome::trace(Trace::new().chain(..).token(..).detail(..))` (feature `trace`) | the package's own description of the call for the person's trace; below |

## Output schemas

`Tool::output_schema` tells callers what a tool returns: the JSON Schema of the value passed to
`Outcome::data`, or of the summary passed to `Outcome::stage` or `Outcome::sign`. The staged
transactions, the signature request, images and what the host adds are not part of it. Derive it
from the type the tool serializes, so the two cannot drift:

```rust
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct Order {
    id: String,
    /// The venue's own record, passed through.
    raw: serde_json::Value,
}

fn output_schema() -> serde_json::Value { aomi_sdk::output_schema::<Order>() }
```

- State the structure at the root: named fields, a typed list or map, or a scalar. A release whose
  whole output is untyped (`serde_json::Value`, `Vec<Value>`, a map of `Value`, an object with no
  fields) is refused with `tools_invalid`. A field inside may be a `Value`, as `raw` is.
- A tool that returns one of several shapes returns an enum, or writes the schema by hand with
  `json!`. A hand-written schema may refer only to itself (`#/$defs/..`).
- `#[serde(skip_serializing_if = "Option::is_none")]` makes a field optional. Without it a `None`
  is written, and declared, as `null`.
- `testing::run_fixture!` and `aomi build test` check each case's output against the schema.

The host stores the output schema apart from the arguments' schema the model gets.

## Names and tokens

Declare contracts and token metadata in `aomi.yaml`. The [EVM lending
example](../examples/evm-lend/packages/evm-lend/aomi.yaml) restricts supply
and withdrawal calls to the connected wallet.

## Trace summaries

Enable the `trace` feature on the generated `aomi-sdk` dependency to describe
a tool call in the person's trace. Keep the generated `engine` range in
`aomi.yaml`.

```rust
use aomi_sdk::{Outcome, Trace, trace::{Market, State, TokenRef}};

Outcome::data(&vaults).trace(
    Trace::new().chain("base").token("USDC").text("Vaults").detail("SparkLend", "$2.58B · Lending"),
)
// also: .quoted(TokenRef::on("base", "WETH"), "0.0548"), .reported("USDC", "100"),
// .glyph("vault"), .glyph_text(glyph, text), .market(Market::new("BTC-USD").side("Long")),
// .count(12, "vaults"), .address(addr), .status(State::Filled)
```

The host sends it on only when the tool returns that outcome without an error (a later
`.trace` replaces it), resolves every chain, token and address itself, and shortens every
string; on `stage` and `sign` outcomes it shows only the details. Never put moved amounts,
wallets or titles in it: the host derives those. A fixture's `trace` field is the summary the
case must set.

## Decode Solana instructions

Enable `svm-idl` on a revision that provides it. This includes `svm`. The
default and `svm` builds leave the IDL decoder out.

```rust
use aomi_sdk::svm::{
    Table, Transaction,
    idl::{DecodedInstruction, Idl, ProgramSchema},
};

fn decode(bytes: &[u8], tables: &[Table], idls: &[Idl])
    -> aomi_sdk::Result<Vec<DecodedInstruction>>
{
    let tx = Transaction::decode(bytes)?;
    let instructions = tx.message.instructions(tables)?;
    let schemas: Vec<_> = idls
        .iter()
        .map(ProgramSchema::from_idl)
        .collect::<Result<_, _>>()
        .map_err(|e| aomi_sdk::err("svm_schema_invalid", e.to_string()))?;
    Ok(instructions.iter().map(|ix| ix.decode(&schemas)).collect())
}
```

Use `aomi_sdk::svm::idl` in a guest or `aomi_idl` directly on a host.
`ProgramSchema` is the single canonical instruction layout representation:
import Anchor, Shank, Native, or Codama IDLs via `ProgramSchema::from_idl(&idl)`
(set `idl.address` first for legacy IDLs without one), or deserialize a
`ProgramSchema` directly from JSON.

```json
{
  "program_id": "11111111111111111111111111111111",
  "format": "native",
  "instructions": [{
    "name": "transfer", "prefix": [2,0,0,0], "data_len": 12,
    "args": [{"name": "amount", "type": "u64"}],
    "accounts": null, "remaining": null
  }]
}
```

- `args` and `accounts` are unknown when omitted or null. Use `[]` for zero.
  Each account role has `name`, `signer` and `writable` requirements, and an
  `optional` flag. Optional slots can be omitted at the end; Anchor also
  accepts the program ID as a placeholder. Set `remaining` to allow or forbid
  extra slots. Actual transaction privileges can exceed the declared minimum.
- `anchor`, `shank` and `prefix` use explicit prefix bytes and Borsh arguments.
  `native` supports fixed-width integers, booleans, public keys and strings
  with a little-endian u64 length.
- For a wrapper/proxy, set `WrapperLayout` (`"wrapper":{"inner_program_id":"…","account_offset":6,"data_offset":8}`,
  where `data_offset` is optional and defaults to the end of outer arguments)
  on the instruction schema. Wrappers stop after eight levels and reject
  out-of-bounds offsets.
- `Transaction::decode(bytes)?.message.wire_instructions(tables)?` returns the
  original body with v1 config separate. Call `ix.decode(&schemas)` or
  `idl::decode_instruction(&schemas, program_id, accounts, data)`. Longest
  nonempty prefix wins: unmatched is `undecoded`, a longest-prefix tie is
  `ambiguous`, and a recognized but incomplete or inconsistent layout is
  `partial` with details in `reasons`.
- `schema.encode_instruction(name, &args, accounts)` encodes non-wrapper
  instructions and verifies them via exact round-trip replay. The crate is a
  pure stateless codec: trust and deployment authentication belong to the host
  registry that selects `schema`.

## Host imports and outcomes

The contract is [`wit/package.wit`](wit/package.wit). A package imports only what the
host provides and checks:

- `wasi:http/outgoing-handler`: HTTPS to hosts listed in `aomi.yaml` `permissions.http`, with
  declared secret slots injected and every reply recorded. Use `http`.
- `secrets`, `chain`, `simulation`, `log`: the modules of the same names; `trace` (1.2):
  `Outcome::trace`.
- WASI clocks, random and the `cli` interfaces Rust std links; the environment is empty and
  stdout and stderr are discarded.

It exports `describe` (the manifest, read at publish) and `call-tool`, which returns one
outcome or a package error. `package!` writes both. The outcomes:

- `Outcome::data`: JSON (and images) for the model.
- `Outcome::stage`: transactions the host stages, reviews and simulates before the
  user signs them (the WIT `prepared` outcome); `then` names the tool to call once one
  confirms. A package never signs or broadcasts.
- `Outcome::sign`: one signature request; the host calls the `then` tool with the
  signature and the package's state.

## Build and test

```sh
cargo build -p hello-reader --target wasm32-wasip2 --release
# target/wasm32-wasip2/release/hello_reader.wasm is the component
cargo test -p aomi-sdk
```

The crate compiles natively, so tools are tested with `cargo test`.
`testing::ctx()` builds a call context and `testing::reply(status, headers,
body)` an HTTP reply to decode.

### Fixture cases

A fixture (`packages/<name>/fixtures/<case>.json`) is one tool call: its
arguments, the HTTP exchanges, chain reads and simulations it must make with
their recorded replies, its exact outcome (`data`, `prepared` for a stage outcome, `sign`,
`error` or a host refusal) and, with feature `trace`, the `trace` summary it sets. The format is `aomi_sdk::fixture` (feature
`fixture`), version 1, with its JSON Schema in
[`schema/fixture-v1.schema.json`](./schema/fixture-v1.schema.json). The same
file runs natively under `cargo test` and as the compiled component in the real
sandbox (`aomi build test`, which also checks staged transactions against the
package's `[contracts]` rows).

`aomi-build-core record` writes a case from one live call, instead of by hand:

```sh
aomi-build-core record packages/evm-lend position-live --tool position --args '{}' \
  --evm-wallet 0x… --rpc base=https://…
```

A package with a secret slot gets its value from an environment variable, and
the case holds `test-<slot>` instead:

```sh
aomi-build-core record sdk/examples/keyed-header price-live --tool price \
  --args '{"ids":["<mint>"]}' --secret JUPITER_API_KEY=MY_API_KEY
```

A case keeps a reply's body and its common headers, so read the file before
committing it. A call is refused when it simulates, reads staged state, needs a
continuation, sends a new time or signature on each run or depends on another
reply header: write those by hand.

With feature `testing` in the package's dev-dependencies, a case is one line:

```toml
[dev-dependencies]
aomi-sdk = { git = "https://github.com/aomi-labs/aomi-sdk", rev = "3f0b8e7e96875a307834d8c6262609c30377d669", features = ["testing"] }
```

```rust
#[cfg(test)]
mod tests {
    #[test]
    fn price() {
        aomi_sdk::testing::run_fixture!("fixtures/price.json");
    }

    #[test]
    fn every_fixture() {
        aomi_sdk::testing::run_fixtures!("fixtures");
    }
}
```

The tool runs through the crate's `package!`, and a mock host answers its host
imports from the file with the sandbox's per-call checks: the `[network]
hosts` allowlist (minus the case's `unlisted`), secret injection into headers
and queries, `aomi-record` numbers, refused redirects, the chain scope and
allowed read methods, simulation senders, and the request, read and
simulation limits. It is strict: a request or read no recorded reply matches,
and a reply left unused, fail the case. Pacing, the timeout and the memory cap
run only in the sandbox. `testing::Case` loads a case for a test that varies
it first; `testing::chain` queues chain reads for a test without a file.
Outside a mock, `http`, `simulation` and `secrets` panic.

## Generated clients

`aomi-openapi gen-client` turns an OpenAPI 3.0 spec into a typed client whose
async methods send through `http` and return
`aomi_progenitor_client::ResponseValue<T>`. Read `.record()` on it before
`.into_inner()` when the reply is evidence; `?` converts its error into a
package error. The generator (`progenitor-impl`) and runtime
(`progenitor-client`) are a fork of progenitor 0.14 (MPL-2.0).
