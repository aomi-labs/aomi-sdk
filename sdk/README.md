# aomi-sdk

The guest SDK for Aomi packages. A package is a WebAssembly component for the
`aomi:package@1.0.0` world (major 1, `aomi_sdk::WORLD`; WIT in [`wit/`](wit), the
contract and its version rules in [`wit/CONTRACT.md`](wit/CONTRACT.md)), built for
`wasm32-wasip2`. A package's `aomi.toml` names its own `version` and the `engine` range of
`aomi:package` versions it works with. The backend runs each call on a fresh sandboxed
instance.

## A package

A package crate is a `cdylib` with an `aomi.toml` beside its `Cargo.toml`:

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
aomi-sdk = { git = "https://github.com/aomi-labs/aomi-sdk", rev = "6bbd16f855dca1c257696fed220833951246138d" }
schemars = "1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

aomi-sdk 8 is not on crates.io yet (the newest there is 7.0.0), so `aomi-sdk = "8"` does not
resolve: pin a git revision. This one is the revision Aomi's runtime and its own packages
(`aomi-labs/packages`) use; `aomi build tool add` writes the revision its `aomi-build-core` was
built from. Add `features = ["evm"]` for typed EVM calls (`contracts!()`) or `["svm"]` for Solana.
Once 8.x is on crates.io, `aomi-sdk = "8"` works.

```rust
use aomi_sdk::{Ctx, Outcome, Result, Tool, http};

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct PriceArgs { coins: Vec<String> }

pub struct Price;                          // exposed as `<package>_price`
impl Tool for Price {
    const NAME: &'static str = "price";
    const DESCRIPTION: &'static str = "Current USD price of coins.";
    type Args = PriceArgs;                 // AUDIENCE / CONTINUATION default to Model / false
    async fn run(args: PriceArgs, _ctx: &Ctx) -> Result<Outcome> {
        let url = format!("https://coins.llama.fi/prices/current/{}", args.coins.join(","));
        let body: serde_json::Value = http::get(url).send().await?.json()?;
        Ok(Outcome::data(body))
    }
}

aomi_sdk::package!(Price);
```

`aomi.toml` declares identity, secret slots and allowed hosts; tools come from
code. See the two examples:

- [`examples/hello-reader`](examples/hello-reader): a keyless reader.
- [`examples/keyed-header`](examples/keyed-header): a builder key the host
  injects as the `x-api-key` header; the package checks `secrets::has` and
  returns the reply's evidence `record()`.

## The surface

| Item | What it does |
|---|---|
| `Tool` | `NAME`, `DESCRIPTION`, `type Args` (schema from schemars), `AUDIENCE` (a `ToolAudience`: `Model` or `Direct`), `CONTINUATION`, `async fn run(args, &Ctx)` |
| `package!(A, B, …)` | exports `describe` and `call-tool`; dispatches by short name and runs the tool to completion |
| `Ctx` | call id, thread id, account id, agent id, wallets, chains, `public`; `ctx.wallet(Family::Evm)`, `ctx.continuation::<T>()` |
| `Outcome::data(json).image(Image::png(bytes).caption(..))` | JSON for the model, up to two images |
| `Outcome::stage(summary).tx(StageTx::evm(args).evidence(n)).then(tool, note, &state)` | transactions for the core staging lanes (`evm`, `svm_ix`, `svm_tx`); `then` names the continuation tool for the last added transaction |
| `Outcome::sign(summary, SignRequest::typed_data(..))`<br>`.then(tool, note, &state)` | one signature request and the continuation tool; state at most 16 KiB |
| `err(code, message)`, `Result` | a package error; the model sees `[code] message` |
| `http::{get, post, put, patch, delete}` | `.query/.header/.json/.body`, `.send().await`; `Response::{status, headers, bytes, text, json, record}` |
| `secrets::{has, hmac_sha256, reveal}` | slots from `aomi.toml`; values stay in the host unless `reveal = true` |
| `chain::evm(id)` | `call`, `balance`, `code`, `nonce`, `block_number`, `receipt`, `transaction`, `read`, `.at(View)`; feature `evm`: `.provider()`, an alloy `RootProvider` over the same reads (a "pending" block argument reads as "latest"; alloy crates re-exported as `aomi_sdk::alloy`) |
| `contracts!()` | a module per `[contracts.<label>]` from `generated/descriptor.json` (`aomi build gen`): `ADDRESS` by chain, plus typed EVM calls with feature `evm`, `pool::supplyCall { .. }.abi_encode()` |
| `chain::svm(cluster)` | `account`, `balance`, `token_accounts`, `signatures`, `transaction`, `read` |
| `simulation::run(&Request)` | `Request::new(chain_id, from)` with `prefix` (staged ids), `calls` and `reads`; returns a `Report` (block, per-call status, return data, gas, logs; per-read bytes). Serde with `0x` hex bytes |
| `svm::Transaction::from_base64(..)` (feature `svm`) | checked legacy/v0/v1 decode. `message.resolve(&chain::svm(cluster))` reads lookup tables with `getAccountInfo` and returns `Instruction`s that serialize as `svm_stage_ix` entries |
| `svm::Instruction::decode(&decoder)` (feature `svm-idl`) | decode one resolved instruction with Anchor or Shank IDLs supplied by the caller |
| `log::emit(Level, msg)` | to the backend's log, tagged with the package and call |

## Decode Solana instructions

Enable `svm-idl` on a revision that provides it. This includes `svm`. The
default and `svm` builds leave the IDL decoder out.

```rust
use aomi_sdk::svm::{Table, Transaction, idl::{DecodedInstruction, Decoder, Idl}};

fn decode(bytes: &[u8], tables: &[Table], idls: &[Idl])
    -> aomi_sdk::Result<Vec<DecodedInstruction>>
{
    let tx = Transaction::decode(bytes)?;
    let instructions = tx.message.instructions(tables)?;
    let decoder = Decoder { idls, wrappers: &[] };
    Ok(instructions.iter().map(|ix| ix.decode(&decoder)).collect())
}
```

Parse each IDL with `Idl::from_json_slice`. Set `idl.address` for a legacy
IDL that omits its program ID. Supply v0 lookup tables in message order.
This path performs no RPC. Hosts can call `aomi_idl::Decoder::decode_instruction`
directly with a program ID, resolved account metadata and instruction bytes.

The longest matching prefix wins. Unknown or ambiguous instructions keep
their data and account metadata with status `undecoded`. A malformed body
also keeps the matched name. Each account's `meta` contains transaction
privileges and `role` contains the IDL declaration when available.

For a wrapper, supply an `idl::Wrapper` with the outer program and instruction
name, inner program ID and first forwarded account index. Declare only the
outer arguments in its IDL. The decoder passes the remaining bytes to the
inner program and reports each layer's status separately. For example,
Rise Flight's proxy forwards accounts starting at index 6 and its inner
instruction follows the eight-byte discriminator.

### Portable schemas and replay

Use `aomi_sdk::svm::idl` in a guest or `aomi_idl` directly on a host.
`ProgramSchema::from_idl(&idl)` imports a candidate. Alternatively, deserialize
a schema from JSON and complete it as evidence becomes available.

```json
{
  "program_id": "11111111111111111111111111111111",
  "format": "native",
  "provenance": "candidate",
  "evidence_refs": ["sample-1"],
  "unconfirmed_fields": ["accounts"],
  "instructions": [{
    "name": "transfer", "prefix": [2,0,0,0], "data_len": 12,
    "args": [{"name": "amount", "type": "u64"}],
    "accounts": null, "remaining": null
  }]
}
```

- `args` and `accounts` are unknown when omitted or null. Use `[]` for zero.
  Each account has a name, signer and writable requirements, and an optional
  flag. Optional slots can be omitted at the end. Anchor also accepts the
  program ID as a placeholder. Set `remaining` to allow or forbid extra slots.
  Actual transaction privileges can exceed the declared minimum.
- `anchor`, `shank` and `prefix` use explicit prefix bytes and Borsh arguments.
  `native` supports fixed-width integers, booleans, public keys and strings
  with a little-endian u64 length. For a wrapper, supply
  `"wrapper":{"inner_program_id":"…","account_offset":6,"data_offset":8}`.
  Offsets start at zero. The data offset must follow the outer arguments.
- `Transaction::decode(bytes)?.message.wire_instructions(tables)?` returns the
  original body with v1 config separate. Call `ix.decode_schema(&schemas)` or
  `idl::decode_instruction(&schemas, program_id, accounts, data)`. An unmatched
  prefix is `undecoded`, a longest-prefix tie is `ambiguous`, and a recognized
  but incomplete or inconsistent layout is `partial`. Inspect `reasons` and
  each nested result. Wrappers stop after eight levels.
- `idl::replay_candidate(&schema, accounts, data)` reports structural results.
  Even a `decoded` result grants no trust. The host must select the deployment
  independently and supply a verified schema from its registry to
  `idl::encode_checked(&schema, &trusted, name, &args, accounts)`. Never use
  request JSON as the trusted argument. Encoding requires identical schemas,
  a nonempty deployment identifier and evidence references, no unconfirmed
  fields and exact replay of the named instruction. Wrappers are decode-only.

## Host imports and outcomes

The contract is [`wit/package.wit`](wit/package.wit). A package imports only what the
host provides and checks:

- `wasi:http/outgoing-handler`: HTTPS to hosts listed in `aomi.toml` `[network]`, with
  declared secret slots injected and every reply recorded. Use `http`.
- `secrets`, `chain`, `simulation`, `log`: the modules of the same names.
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
their recorded replies, and its exact outcome (`data`, `prepared` for a stage outcome, `sign`,
`error` or a host refusal). The format is `aomi_sdk::fixture` (feature
`fixture`), version 1, with its JSON Schema in
[`schema/fixture-v1.schema.json`](./schema/fixture-v1.schema.json). The same
file runs natively under `cargo test` and as the compiled component in the real
sandbox (`aomi build test`, which also checks staged transactions against the
package's `[contracts]` rows).

With feature `testing` in the package's dev-dependencies, a case is one line:

```toml
[dev-dependencies]
aomi-sdk = { git = "https://github.com/aomi-labs/aomi-sdk", rev = "6bbd16f855dca1c257696fed220833951246138d", features = ["testing"] }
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
