# The `aomi:package` contract

The contract between a sandboxed Aomi package and the host that runs it. The WIT is
`package.wit` beside this file; where the two disagree, the WIT wins. The section numbers are
stable: the WIT and the SDK cite them.

Current version: **`aomi:package@1.1.0`** (major 1). The host serves the versions in
`aomi_sandbox::SERVED`.

## 1. The contract in fifteen lines

1. One world, `aomi:package@1.1.0`. Two exports: `describe()` (at publish and load only) and
   `call-tool(name, args, ctx)`.
2. `ctx` has eight typed fields: call id, thread id, account id (none for guests), agent id,
   wallets in scope, the agent's chains, `public`, and an optional continuation. No attribute
   bag, no secret values.
3. A tool returns one of three outcomes: `data` (JSON plus up to two images), `prepared`
   (transactions to stage; the SDK calls it `Outcome::stage`), `sign` (one signature request
   plus the tool to call next and opaque state).
4. Staging only stages. The model then simulates and commits, as it does for Aomi's own
   stagers.
5. A signature continuation is stored with the exact signature request in the host's commit
   stage. The follow-up call gets the state and the signature in `ctx.continuation`.
6. Host functions: `secrets` (has, hmac-sha256, reveal), `chain` (evm-read with an explicit
   view, svm-read), `simulation.run` (stateless), `log.emit`, plus WASI HTTP, clocks and random.
7. Chain reads are allowlisted read-only JSON-RPC methods, so the SDK's alloy provider is a
   pass-through transport.
8. Secret values never enter the sandbox unless a builder slot says `reveal = true`. The host
   injects them into requests to the hosts the slot lists.
9. The host records every HTTP reply. Evidence counts only as a reference to that record.
10. Per-host pacing (`rate`, `burst`) is declared in the manifest and shared by all calls of
    the package in one host process.
11. Images travel as bytes with a `data` outcome.
12. `audience = direct` tools are never shown to the model. Channels call them.
13. `aomi.toml` declares identity, **version** and **engine**, secret slots, network hosts and
    pacing, capabilities, skills, guards and limits, and (1.1) the titles, names and tokens a
    person sees (§17). Tools come from `describe`.
14. Every call runs on a fresh pooled instance with an empty environment, discarded stdout and
    stderr, no files, no sockets, a 30 s wall clock and a 64 MiB memory cap.
15. Versions: a component imports the interfaces at the version it was built with; `engine` is
    the range its author accepts; 1.x only grows, anything else is 2.0, served side by side
    (§14, §15). Errors are one line, `[code] message`, from a fixed list (§9).

## 2. Exports and the call context

`describe() -> manifest { contract, tools: [tool-def { name, description, schema, audience,
continuation }] }`. The host runs it at publish, stores the tools on the release row, and runs
it again at load. `contract` is the major the component was built for and must equal the
host's (`WORLD`, 1); otherwise `contract_mismatch`. The host adds `wallet_id` to every tool
schema, and a required `commit_id` (plus an optional `source_tx_id`) to tools that set
`continuation`, then normalizes the schema for strict model providers.

`call-tool(name, args, ctx) -> result<outcome, tool-error>`. `name` is the short name; the host
exposes `<package>_<name>` (`-` becomes `_`), at most 64 bytes. `args` is the model's or the
channel's JSON with the host's own fields (`wallet_id`, `commit_id`) removed.

| Field | Type | Meaning |
|---|---|---|
| `call-id` | string | this call |
| `thread-id` | string | the chat thread |
| `account-id` | option<string> | the signed-in person; none for guests |
| `agent-id` | string | the thread's agent, `publisher/name` |
| `wallets` | list<wallet> | wallets in scope after the host's `wallet_id` scoping, at most one per family |
| `chains` | list<chain> | the chains the agent allows; reads, simulations and outcomes outside it fail |
| `public` | bool | a group chat or other public answer: person secret slots are unavailable |
| `continuation` | option<continuation-data> | set by the host from `commit_id` (§4) |

Deliberately absent: secret values (slots only, §6), host policy (safety mode, simulation
verdicts, broadcast rules), wallet ids and labels (the model's `wallet_id` chooses), and
per-person settings.

## 3. Outcomes

**`data { value, attachments }`.** `value` reaches the model as the tool result, or the
channel for a direct tool. The host redacts secret values and replaces each attachment with
`{id, type, caption}`. Do not use a top-level `error` key for success; return a `tool-error`.

**`prepared { summary, txs, failure-rules }`** (SDK: `Outcome::stage(summary).tx(StageTx)`).
Each `prepared-tx` names its staging lane (`evm-stage-tx`, `svm-stage-ix`, `svm-stage-tx`),
that lane's arguments, an optional `evidence` (the sequence number of one of this call's HTTP
records, §6) and an optional `follow-up` (a `continuation` tool of the same package to call
after the transaction). The host checks that the family is declared in
`[capabilities] transactions` and every chain is in `ctx.chains`, adds its own bookkeeping, and
guards assess every leg. A package may not set `prepared`, `routed_plan_id`, `wallet_id`,
evidence bodies, or `broadcaster` — except `"broadcaster": "venue"` when paired with a `follow-up`
on a transaction staging lane (`prepared_field_forbidden`); a family not declared is
`prepared_not_declared`; a bad evidence reference is `evidence_invalid`.

**`sign { summary, request, then }`** (SDK: `Outcome::sign(summary, request).then(tool, note,
&state)`). `request` is EIP-712 typed data, an EVM personal message or a Solana message, each
with a description. The host checks it against `[[capabilities.signatures]]`
(`sign_not_declared` otherwise) and runs its own message-commit path: signer from the scoped
wallet, signing chain rules, signature guards. The model gets a `commit_id` and, once signed,
calls `<package>_<then.tool>` with it.

## 4. Signature continuation

One mechanism for `sign` outcomes and for transaction follow-ups.

1. The package returns `then { tool, note, state, expires-at }`. `state` is the package's own
   JSON, at most 16 KiB.
2. The host stores it with the exact signature request in the commit stage it already
   persists, bound to the package id and the continuation (tool plus state). A retry returns
   the saved stage only when the request and the continuation both match.
3. On the follow-up call the host checks the thread and owner, that the stored tool is the
   called tool of the same package, the commit state (confirmed with a signature for `sign`;
   any state for a transaction follow-up) and the expiry, then sets
   `ctx.continuation { commit-id, state, signature, tx-hash, commit-state, source-tx-id }`.
   Any failed check is `continuation_invalid` with the reason (missing, foreign, expired,
   used, unsigned). In a batch, `source-tx-id` is the staged transaction the host resolved; an
   ambiguous request is refused, never resolved to the first match.
4. A `sign` continuation expires at `min(expires-at, outcome time + 30 min)` and is spent when
   the follow-up returns a non-error outcome; an error leaves it usable, so a failed venue call
   can be retried (making that call idempotent is the package's job). Transaction follow-ups
   are not spent: status can be asked until they expire.

## 5. Host functions

| Function | Parameters → result | Host checks | Limit per call |
|---|---|---|---|
| `secrets.has` | slot → bool | declared; person slots false for guests and when `public` | — |
| `secrets.hmac-sha256` | slot, message → 32-byte MAC | slot has `hmac = true`; key decoded per `encoding` | 64 KiB message |
| `secrets.reveal` | slot → string | `owner = "builder"` and `reveal = true`; the value joins redaction | — |
| `chain.evm-read` | chain-id, view, method, params → { result, at } | method allowlist (WIT); chain in `ctx.chains`; block parameter `latest` or absent; `staged` ids exist, are unique, on this chain, of a wallet in scope | 32 reads, 1 MiB each |
| `chain.svm-read` | cluster, method, params → { result, at } | method allowlist; cluster in `ctx.chains`; latest only | shares the 32 |
| `simulation.run` | { chain-id, from, prefix, calls ≤ 16, reads ≤ 16 } → { block, block-hash, calls, reads } | chain allowed; `from` an EVM wallet in scope; prefix as `staged`; isolated fork, no faucet, nothing kept | 4 runs |
| `log.emit` | level, message | redacted; tagged with package, release and call | 64 lines × 1 KiB |
| `continuation.signed-transaction` | — → `option<string>` | call has a resolved continuation; returns signed tx payload only for a venue-broadcast commit awaiting broadcast | — |
| `wasi:http` | standard | §6 | 16 requests, 8 MiB of replies |
| clocks, random | standard WASI | real wall and monotonic clocks, host CSPRNG | — |

EVM views: `latest`, `block(n)` (never falls back), and `staged(ids)`: latest after replaying
this thread's staged transactions in order. An unknown method is `chain_method_not_allowed`; a
view the method cannot serve is `view_unsupported`.

The WASI imports the world names (`wasi:*@0.2.12`) are part of the contract's major: a host
serving 1.x links exactly that set (§15).

## 6. Secrets and HTTP

**Slots** (`[[secrets]]`): `name`, `owner = "builder" | "person"`, `description`, `required`,
`hosts` (the hosts it may reach), and exactly one use: `header` (with an optional
`format = "Bearer {}"`), `query`, `hmac = true` (with `encoding = "utf8" | "base64"`), or
`reveal = true` (builder slots only). Injection happens on every request to a listed host when
the slot has a value, after the HTTP record is taken, so values never enter the record. A
required person slot in a `public` chat fails the call with `continue_in_dm`.

**Allowed hosts.** `[network] hosts` are exact names: HTTPS on port 443, no wildcards. A request
to an unlisted host fails with `http_host_not_allowed` before any connection. Resolved addresses
must be public. Redirects are refused with `http_redirect_refused`; the 3xx reply is still
recorded.

**Pacing** (`[[network.pace]]`): `host`, `rate = "<n>/<duration>"`, `burst`, `weights`
(path-prefix cost), `max_wait` (default 4 s, at most 10 s), `skip_with` (no pacing when that
slot has a value). A token bucket per (package, host) per host process, shared by all calls. A
request waits up to `max_wait`, then fails with `http_paced`. A 429 empties the bucket for
`Retry-After` and is returned unchanged; the host never retries.

**Evidence record.** Every reply gets a record `{ seq, host, method, path, status,
body_sha256, body }`; `seq` counts from 0 per call and the host sets the response header
`aomi-record: <seq>` (the SDK's `Response::record()`). A body over 1 MiB keeps its hash only and
cannot be evidence. `prepared-tx.evidence = seq` is the only way a package names evidence.

## 7. Images and direct tools

**Images.** A `data` outcome carries up to two attachments `{ kind: png | jpeg, bytes,
caption ≤ 1024 chars }`, each at most 5 MiB, apart from the 256 KiB JSON cap. The host checks
the magic bytes (`attachment_invalid`). The model sees `{id, type, caption}`, never the bytes.

**Direct tools.** `audience = direct` tools are kept out of the model's catalogue and tool
search and are called only by channel shortcuts, buttons and replies. Their `data.value` is the
channel reply `{text?, controls?, tx?}`; the model never sees it.

## 8. The manifest

Each package folder has `aomi.toml`; the project root lists `[[packages]] path` and
`[[agents]]`. The JSON Schema is `spec/aomi.schema.json`.

| Table / key | Req. | Meaning |
|---|---|---|
| `[package] name` | yes | `[a-z0-9-]`, the tool prefix; the publisher comes from the uploader |
| `description` | yes | the Library card's line |
| `version` | yes | the package's semver version, `MAJOR.MINOR.PATCH`, pre-release allowed (`1.4.0-beta.1`), build metadata (`+…`) refused. The same version cannot be published twice |
| `engine` | yes | a Cargo version range (`^1.0`, `~1.2`, `>=1.0, <2`; a bare `1.0` means `^1.0`) over the `aomi:package` versions the package works with |
| `display_name`, `icon`, `chains`, `tags` | no | the Library card |
| `onchain` | no | 1.1: path of a `.toml` file of more `[onchain.<label>]` sections (§17) |
| `skills` | no | `{ id, path, description }`, markdown files in the bundle |
| `guards` | no | path to `guards.json` |
| `[[secrets]]` | no | §6 |
| `[network] hosts`, `[[network.pace]]` | no | §6 |
| `[capabilities] transactions` | no | `["evm"]`, `["svm"]` or both; needed for `prepared` |
| `[[capabilities.signatures]]` | no | needed for `sign` |
| `[tools.<name>]` | no | per-tool settings: `writes`; 1.1: `title`, `icon`, `group` (§17) |
| `[onchain.<label>]` | no | contracts, programs, accounts and tokens the package calls or reads, with their checks; 1.1: `name`, `icon`, `token`, `account`, read titles, `amounts` (§17) |
| `[limits]` | no | §9 |

```toml
[package]
name = "price"
description = "Token prices from DefiLlama."
version = "1.4.0"
engine = "^1.0"

[network]
hosts = ["coins.llama.fi"]
```

**Old keys.** A release stored before versioning names the engine `world = N` (and before SDK 8,
`contract = N`). Both still read in stored releases, as `engine = "^N.0"`, with no version (its
release number stands in as `0.0.<number>`). Packing and publishing refuse them, and writing
`engine` beside either is refused.

**Provenance.** Packing adds a generated member, `provenance.json`: the packer's version (and
source revision), the SDK version the component was built with, the `aomi:package` interfaces
it imports, and the bundle format. A folder file of that name is not packed.

## 9. Limits, errors and runtime guarantees

| Limit | Default | Max (via `[limits]`) |
|---|---|---|
| Wall clock per call | 30 s | 120 s (`timeout_s`) |
| Memory | 64 MiB | 256 MiB (`memory_mib`) |
| Result JSON | 256 KiB | — |
| Attachments | 2 × 5 MiB | — |
| HTTP | 16 requests, 8 MiB of replies | 64 requests (`http_requests`) |
| Chain reads | 32 | 128 (`chain_reads`) |
| `simulation.run` | 4 runs × 16 calls + 16 reads | — |
| Continuation state | 16 KiB | — |
| Bundle / publish compile | 10 MB / 60 s | — |

Codes a call can fail with (`aomi_sandbox::ErrorCode`); the model sees `[code] message`,
redacted:

| Code | When |
|---|---|
| `package_timeout`, `package_memory`, `package_trap` | limits, trap or `exit` |
| `result_too_large`, `attachment_invalid` | caps, bad image |
| `http_host_not_allowed`, `http_redirect_refused`, `http_limit`, `http_paced` | §6 |
| `chain_not_allowed`, `chain_method_not_allowed`, `view_unsupported`, `chain_read_limit`, `chain_read_failed` | §5 |
| `secret_missing`, `secret_not_revealable`, `continue_in_dm` | §6 |
| `prepared_not_declared`, `prepared_field_forbidden`, `evidence_invalid`, `sign_not_declared` | §3 |
| `continuation_invalid` | §4 |
| `package_off` | the package is not on in this chat |
| `package_unavailable` | the release could not be loaded this call; try again later |
| `contract_mismatch` | component and host majors differ |
| any `tool-error.code` | the package's own |

Codes a release can be refused with at pack or publish (`aomi_spec::RejectionCode`):

| Code | When |
|---|---|
| `bundle_invalid`, `manifest_invalid`, `too_large` | the bundle or `aomi.toml` |
| `not_a_component`, `compile_too_slow`, `tools_invalid`, `contract_mismatch` | the component and its `describe()` |
| `version_invalid` | `[package] version` missing, not semver, or with build metadata |
| `engine_invalid` | `[package] engine` missing or not a range |
| `engine_mismatch` | the component imports an `aomi:package` version outside `engine` |
| `engine_unsupported` | the component imports, or `engine` only admits, versions this host does not serve |
| `provenance_invalid` | `provenance.json` missing, malformed, or not what the component says |
| `version_exists` | that version of the package is published already (host, HTTP 409) |
| `range_invalid`, `range_unsatisfied` | an agent's `publisher/name@range` is malformed, or no promoted release matches it |

**Guarantees to a package.** A fresh instance per call from the release's precompiled form. No
memory survives between calls. The environment, arguments and stdin are empty, stdout and
stderr are discarded (`log.emit` is the log), and terminals report none. There is no
filesystem and no raw socket; outbound HTTP goes only through `wasi:http`. Futures may run
concurrently inside one call; there are no threads and no work after the call returns. A call
is cancelled on timeout or turn cancel, and its in-flight HTTP is aborted.

## 10. The SDK surface

```rust
use aomi_sdk::{chain, http, secrets, Ctx, Family, Image, Outcome, Result, SignRequest, StageTx, Tool};

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct QuoteArgs { token: String }

pub struct Quote;                                    // exposed as `price_quote`
impl Tool for Quote {
    const NAME: &'static str = "quote";
    const DESCRIPTION: &'static str = "The USD price of a token.";
    type Args = QuoteArgs;                           // AUDIENCE / CONTINUATION default to Model / false
    async fn run(args: QuoteArgs, ctx: &Ctx) -> Result<Outcome> {
        let reply: serde_json::Value = http::get(&format!("https://coins.llama.fi/prices/current/{}", args.token))
            .send().await?.json()?;
        Ok(Outcome::data(reply))
    }
}
// Outcome::data(..).image(Image::png(bytes)), Outcome::stage(summary).tx(StageTx::evm(..)).then(..),
// Outcome::sign(summary, SignRequest::typed_data(..)).then(tool, note, &state).
// A continuation tool sets `const CONTINUATION: bool = true` and reads `ctx.continuation::<State>()`.
aomi_sdk::package!(Quote);
```

`aomi_sdk::package!` also marks the component with the SDK version, which packing records in
`provenance.json`.

## 11. Port check

Dropped: it described porting the apps that preceded packages.

## 12. Decisions

Settled for 1.0.0: guests get no account id; routed returns are gone (staging only stages);
per-person package settings are not in the call context; a swap fee key is a builder slot with
`reveal = true`, not a host function.

## 13. Not verified

Nothing listed for 1.0.0.

## 14. Versions

- The WIT package is `aomi:package@MAJOR.MINOR.PATCH`. A component imports each interface it
  uses at the version it was built with, e.g. `aomi:package/chain@1.0.0`. An interface the code
  never calls is not imported; `types` always is.
- `[package] engine` is the range of `aomi:package` versions the author accepts. Packing and
  publishing read the component's imports and refuse any outside `engine`
  (`engine_mismatch`) or outside what the host serves (`engine_unsupported`). A text-only
  package imports nothing; its `engine` must still admit a served major.
- The host serves the versions in `aomi_sandbox::SERVED` (today `["1.1.0"]`): an import is
  served when an entry of the same major is at or above it. The runtime checks each stored
  release the same way before loading it (`aomi_spec::version::check_stored`).
- `provenance.json` records the rest: the packer's version, the SDK version and the imported
  interfaces.
- `[package] version` is the package's own semver, independent of the contract's. Agents name
  packages by range (`alice/price@^1.4`, default `^<major of the live release>`); a tool rename
  or removal is a major bump of the package.

## 15. Compatibility rules

- **1.x may only add**: a new interface; a new function in an existing interface; new types used
  only by those; new optional `aomi.toml` keys (§8). Each addition bumps the minor. A manifest
  that uses a key of minor N needs an `engine` that admits no version below N. A component that uses an addition imports the
  new minor, and an older host refuses it (`engine_unsupported`). Existing components link
  unchanged (wasmtime matches semver-compatible imports).
- **Patch**: comments and documentation only.
- **Anything else is 2.0**: renaming or removing a function, interface, type, field or case;
  changing a signature, record, variant or enum (adding a case to `outcome` included); changing
  what an existing call means or refuses.
- **2.0 is served side by side.** `aomi-sandbox` links a second binding module (`bindings::v1`,
  `bindings::v2`), `SERVED = ["1.y.z", "2.0.0"]`, the `describe()` check runs per major, and 1.x
  packages keep running unchanged. No host drops a major while a live release imports it.
- **Host-side limits** (§9) tighten only with a dated note in this file and a release in which
  packages that exceed them were told first.

## 16. Changelog

- **1.0.0** (2 Dec 2026): the first frozen version.
- **1.1.0** (7 Dec 2026): `continuation.signed-transaction` for venue-broadcast continuations,
  and `"broadcaster": "venue"` on prepared transaction legs that carry a `follow-up`. Titles,
  names and tokens for display (§17): `[package] onchain`, `[onchain.<label>]` `name`, `icon`,
  `token`, `account`, read titles and `amounts`, `[tools.<name>]` `title`, `icon`, `group`, and
  the `x-aomi` schema keyword on tool fields; a manifest using any of them needs
  `engine = "^1.1"`. Components built for 1.0 link unchanged.

## 17. Titles and chips

What a person sees for a call in the trace and on the review card comes from the package's
declarations; the host renders them (`aomi_spec::display`) and adds its own templates for its
built-in tools. Nothing is read from a chain to render: every value comes from the call itself.

**Where titles are.** `[onchain.<label>.title] <function> = "…"` for a contract's writes and its
reads (EVM view and pure functions; Solana: the account types the program's IDL declares), and
`[tools.<name>] title = "…"` for a package tool. A title is a few words on one line that start
with a letter or digit, without control, line or paragraph separator, direction or invisible
characters, and at most **48
wide**: its characters, each placeholder counted as 6 whatever its name (`Swap {amount_in}
{token_in} for {result.amount_out} {token_out}` is 12 + 4 × 6 = 36). A write without one shows as
the package and the function. A release whose engine a 1.0 host could run keeps 1.0's rule:
write titles only, at most 48 characters as written, words before the first `{`, each
placeholder an argument declared `address`, `pubkey` or `publicKey` itself (not through an alias
of any name, an `option` or an account), by name or (unnamed)
by any number spelling its position (`{0}`, `{00}`) (`{chain}` then names an argument called
`chain`). A stored title that does not show as written (1.0 refused only line feeds) renders no
heading.

**Values.** A call's inputs by name (an unnamed EVM argument by position, a tuple or struct member
as `<arg>.<member>`; Solana instructions also name their accounts), and a read's or tool's
outputs as `result.<name>` (`result.0` for an unnamed one). `result.` always means an output: an
input named `result` (and its members) is never named by a title or binding. A write, and a tool marked `writes =
true` or returning a `prepared` or `sign` outcome, has no outputs. A name two values share (two
ABI arguments, an argument and an account, two accounts of flattened groups) is never shown,
and nor is anything below it, an array's elements included. A tool's field is its property by
name, literally: brackets in a name are part of it, a number names a property and never an array's
element, and a result declared an object is read only as one. A tool property with a dot in its
name is no value. A Solana type resolves as the decoder resolves it: through `defined` references
and `option`, at most 16 references in a row (an `option` is a wrapper and counts none); a
reference the IDL does not have, or a longer chain (a type that refers to itself), anywhere a
value of a listed instruction or account type can reach (struct members at any depth, enum
payloads, option, vec and array elements), fails the check, titled or not, and the decoder
alike (a 1.0 release, which never checked, only for its titled writes; any other instruction or
account type that does not resolve shows untitled and hides nothing else). The encoder and decoder hold the same bounds: values nested at most 64 deep, at most
65 536 array or vec elements of no width (an empty struct) in one value.

| Placeholder | Shows |
|---|---|
| `{x}`, an address or public key | the person's wallet name, else a token the host vouches for (symbol), else a contract some package's `[onchain]` names, else a short address (`0x8335…2913`) |
| `{x.name}` | a vouched token's full name (`USD Coin`); any other address as its short address |
| `{x}`, an unsigned integer | only when bound to a token (below): whole tokens, cut to six decimals (`1.5`, `<0.000001`, `all` for the type's largest value) |
| `{chain}` | the call's chain (`Base`); a tool needs exactly one `#[aomi(chain)]` field |
| a tool's `#[aomi(token)]` field | an address as above; a symbol the host vouches for; any other symbol escaped, cut to 16 characters and quoted |
| a tool's `#[aomi(chain)]`, `#[aomi(wallet)]` field | the chain's name; the wallet's name, else its short address |

Any other type (`bool`, `string`, bytes, an unbound integer) cannot be a placeholder. A title
renders only when every value it names resolves: text that is no address where an address goes,
a chain the host does not know (its values are then no chips either), or base units of a token whose decimals it does not know leave
the title to the host's fallback. An amount shows only when the call names its token on a
known chain (a symbol the host does not know included): with its token value missing the whole
title falls back, never `Pay 5`. A value that is `null` or text of only spaces is missing, and a
placeholder that would show nothing leaves the title to the fallback.

**Amounts.** `[onchain.<label>.amounts] <integer> = "<token address argument>"` (or
`"result.<output>" = …` for a read, or `= "native"` for the chain's coin) binds an integer to a
token's decimals in every write and read that has both. A binding that applies nowhere is
refused. An array's elements are `<arg>[]` (`swaps[].fromAmount` for a member of
each tuple; one array deep) and bind element by element: `"amounts[]" = "coins[]"` (an array of
addresses), or `"amounts[]" = "tokens[]"` (the contract's `tokens` list, in order); a single
integer binds to the listed token a single integer argument indexes, `dx = "tokens[i]"`. Two
arrays of fixed length (`uint256[3]`, `[u64; 3]`, the list) pair only when equally long. Each
non-zero element is a chip; a title never names an array's elements. When the call's arrays are
not as long as each other at run time (or an index picks no listed token), each non-zero amount
is still a chip, of no token. `tokens[..]` names the list only where no top-level value of the
call (argument, account, output; any type, shown or not) is called `tokens`; there `tokens[]` is
that value. The list's order is the package's claim about the contract: approving the release
includes checking it against the pool's own token order. A tool binds with `#[aomi(amount = "<token field>")]` (whole tokens, such as `"0.46"`)
or `#[aomi(amount_raw = "<token field>")]` (base units). A tool amount is a string or an integer:
a JSON number loses digits. A token field's chain is the chain field it names, else the tool's one
chain field, else the call's; a named chain field without a value shows nothing, never another
chain. A tool with two chain fields names one for each token, and takes no `{chain}`, wallet field
or `native` amount.

**Contracts, accounts and tokens.**

| Key on `[onchain.<label>]` | Meaning |
|---|---|
| `name` | the contract's name in titles and chips, at most 32 characters without braces or invisible characters (`"Aave pool"`) |
| `icon` | path of a monochrome SVG (icons, below); the package icon when unset |
| `token = "aomi/tokens"` | a token Aomi's token registry package names; symbol, name, decimals and icon come from there |
| `token = { symbol, name, decimals, icon?, underlying? }` | a token the package's protocol issues: symbol 1 to 16 ASCII letters, digits or `. _ + $ -`, name at most 40 characters, `decimals` one number or one per chain of `address` (at most 36), `underlying` the label of the token it is a receipt for |
| `tokens = ["dai", "usdc", "usdt"]` | `[onchain]` labels, each deployed on every chain of `address`: the tokens `amounts` names as `tokens[]` or `tokens[<index>]` (a Curve pool's coins) |
| `account = true` | Solana: a plain account the agent reads (a market, a state): an address, a name and an icon, no IDL, title or token |

Under 1.1 no two labels share an address on a chain. Whether a declared token shows as a ticker
is the host's decision: a verified release's declarations, Aomi's registry first. The release
check always holds token entries against the live verified `aomi/tokens` release, one symbol,
name and decimals per chain and address, and each chain's native coins as the SDK lists them
(`aomi_spec::NATIVE_COINS`, the same for the host and locally `aomi-build-core check --tokens
<folder>`, required for a package with token entries). It refuses a `token =
"aomi/tokens"` entry at an address the registry does not have, an own token at a registry
token's address unless its symbol, name and decimals there are the registry's, and an own token
whose symbol or name reads as a registry token's symbol or name, or the native coin's (case,
`0`/O, `l`/`1`/I, `rn`/m and the like), on that chain. The registry's own release is not held
against itself.

**Icons.** Every icon of a 1.1 release (package, contract, token, tool) is a square monochrome SVG
(§8) of static shapes only: `svg g defs symbol use path rect circle ellipse line polyline polygon
clipPath mask linearGradient radialGradient stop title desc`, with geometry, paint, opacity,
clip, mask, gradient and `href` (`#id`) attributes, `mask` and `clip-path` only `none` or
`url(#id)`; no animation, filter, text or foreign
element or attribute. A token icon is at most 8 KB, any other 32 KB. The release envelope binds
each contract and token icon's sha256, so changing an icon's bytes needs approval again. A 1.0
release's package icon keeps §8's rule.

**`[package] onchain = "onchain.toml"`.** A file of `[onchain.<label>]` sections in the same
schema, read as if written in `aomi.toml`; a label in both is refused. The file is a bundle
member; the release row's manifest holds the merged sections.

**Tools.** `[tools.<name>]` takes `title`, `icon` (a monochrome SVG path) and `group` (the
argument that alone may differ between calls the host folds into one row). A tool's fields
carry their display type in the schema keyword `x-aomi`: `"chain"`, `"wallet"`, `"token"`,
`{"token": "<chain field>"}`, `{"amount": "<token field>"}` or `{"amount_raw": "<token field>"}`,
on top-level fields only. The SDK writes them from `#[aomi(..)]` attributes under
`#[aomi_sdk::fields]`; `Tool::result_schema` puts the `data` value's schema under the root's
`x-aomi.result`, which `{result.<field>}` names. The release check refuses a malformed `x-aomi`,
a field it names that is missing or of the wrong type, and a title or group that names what the
tool does not have. The host strips `x-aomi` from schema nodes before a model sees the schema.
Tool titles and annotations are outside the release envelope: the host checks that a token a
tool title names is one the call touches before it trusts the title. The check
(`aomi_spec::display::ToolView::of`) resolves a tool's fields and title once; the host keeps
that view and renders each call with it.

**Chips.** From every typed value of the call: amounts with their token and their exact quantity
where known (`units` in base units, `whole` in whole tokens; equal amounts are one chip, `count`
how many values hold it), then amounts of no token (`unbound`: the token value is no address or
symbol the host knows, an index picks no listed token, or arrays differ in length; the amount as
the call holds it, the chain its token's as for any amount, whether the token resolves or not,
and none when that chain is missing or unknown), then tokens the host vouches for,
contracts some package names and the person's wallets, each once. Every non-zero amount bound to
a token is a chip. Of addresses only resolved values are: never the called contract, the Solana
account read or its program, an unknown address, an unknown symbol or an unnamed wallet.
Solana keys compare exactly, EVM addresses in any case (chips carry them in lower case). The
host adds the chain.

**1.1 keys.** Any key above (`[package] onchain`; `name`, `icon`, `token`, `account`, `amounts`
on `[onchain]`, even `account = false` or `amounts = {}`; `tokens`; a read's title; a 1.1 placeholder in a
write title; `title`, `icon` or `group` on `[tools]`; `x-aomi` in a tool's schema) needs an engine
no 1.0 host could run: `^1.1`, not `^1.0` or `^1.0.1`.

**Coverage.** `aomi build check` lists in `untitled` every model tool without a title, every
`[onchain]` write without one, and every read (Solana: account type) a skill names as a word
without one; `aomi build doctor` warns about the last two.
