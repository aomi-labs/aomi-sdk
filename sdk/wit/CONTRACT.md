# The `aomi:package` contract

The contract between a sandboxed Aomi package and the host that runs it. The WIT is
`package.wit` beside this file; where the two disagree, the WIT wins. The section numbers are
stable: the WIT and the SDK cite them.

Current version: **`aomi:package@2.7.0`** (major 2). The host serves the versions in
`aomi_sandbox::SERVED`: `2.7.0`, including 2.0 to 2.6 imports (§15).

## 1. The contract in fifteen lines

1. One world, `aomi:package@2.7.0`. Exports: `describe()` (at publish and load only),
   `call-tool(name, args, ctx)`, the `reader` interface for position readers (§2a) and,
   in `guarded-package`, the `guard` (§2b) and `wrap` (§2c) interfaces.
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
   view, svm-read), `simulation.run` (stateless), `log.emit`, `trace.set`, plus WASI
   HTTP, clocks and random.
7. Chain reads are allowlisted read-only JSON-RPC methods, so the SDK's alloy provider is a
   pass-through transport.
8. Secret values never enter the sandbox unless a builder slot says `reveal: true`. The host
   injects them into requests to the hosts the slot lists.
9. The host records every HTTP reply. Evidence counts only as a reference to that record.
10. Per-host pacing (`rate`, `burst`) is declared in the manifest and shared by all calls of
    the package in one host process.
11. Images travel as bytes with a `data` outcome.
12. `audience = direct` tools are never shown to the model. Channels call them.
13. `aomi.yaml` declares identity, **version** and **engine**, secret slots, network hosts and
    pacing, capabilities, skills, guards and limits. Tools come from `describe`.
14. Every call runs on a fresh pooled instance with an empty environment, discarded stdout and
    stderr, no files, no sockets, a 30 s wall clock and a 64 MiB memory cap.
15. Versions: a component imports the interfaces at the version it was built with; `engine` is
    the range its author accepts; 2.x only grows, anything else is a new major (1.x → 2.0 was one
    coordinated cut, not served side by side; §14, §15). Errors are one line, `[code] message`, from a fixed list (§9).

## 2. Exports and the call context

`describe() -> manifest { contract, tools: [tool-def { name, description, schema, audience,
continuation }] }`. The host runs it at publish, stores the tools on the release row, and runs
it again at load. `contract` is the major the component was built for and must equal the
host's (`WORLD`, 2); otherwise `contract_mismatch`. The host adds `wallet_id` to every tool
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

### 2a. The read-only door

A package may also export position readers. `describe()` lists them as `readers:
[reader-def { name, part }]` beside `tools`; each tool-def also carries `writes:
option<bool>` and `icon: option<string>` (the Tool's `WRITES` and `ICON`, which replace 1.x's
`[tools.<name>]`). The exported interface `reader` serves the readers. It is an interface,
not two more world functions, because a world-level export named `read` collides with libc's
`read` in the core module.

`reader.confirm(reader, contract, read-context) -> result<bool, tool-error>`: the claim step.
Is `contract` one of this reader's? The host calls it once per (chain, contract) for everyone
and caches the answer; a `claim.confirm` function in the manifest replaces it.

`reader.discover(reader, wallet, read-context) -> result<list<item>, tool-error>`: the
discover step, for a contract claimed by `claim: { api: rust }`. The items the reader's API
knows for `wallet`, which no inventory lists; the host passes them to `read`, and the chain
decides. A reader of no such contract answers an empty list.

`reader.read(reader, items, wallet, read-context) -> result<list<position>, tool-error>`: the
read step. `items` are the claimed things for this wallet, each one of four shapes (`item`):
`contract(address)`, `nft({ contract, id })`, `account(key)`, `market(id)`; a reader takes one
shape, and an item of another fails the call (`invalid_items`). `wallet` is an address.

`read-context { chain, block }`: one chain, pinned to `block(n)` when given. A reader call runs
on a fresh instance with `chains = [chain]`, no wallets in scope and `public = true` (no person
secrets); every other check and limit is a tool call's. A pinned call's EVM reads are served at
`block(n)` whatever view the package asks for (`latest` reads the pin; another block or a staged
view is refused with `view_unsupported`), and its Solana reads are refused.

A `position` is raw facts only: `kind`, one of `receipt`, `vault`, `pool-share`,
`concentrated`, `lending`, `staked`, `claim`, `perp`, `contingent`; `contract`; an optional
`id`; `legs: [leg { role, asset, amount }]` with `role` one of `held`, `total-supply`,
`reserve`, `underlying`, `supplied`, `borrowed`, `collateral`, `staked`, `reward`,
`claimable`, `fees`, `long`, `short`, `outcome`, `asset` a lowercase address (or a mint) and
`amount` a raw integer as a decimal string; and for `concentrated` a `range { lower, upper,
liquidity }`. The host adds symbols, decimals, prices and values.

During `reader.read`, `quotes.set` optionally supplies the current tick (or active bin and bin
step in basis points) for a concentrated position, or a USD-settled perp quote in millionths
of a dollar. The first two underlying legs give the pool order for a range. Ticks have an
exclusive upper bound, bins an inclusive one. The host accepts one quote per (contract, id)
with nonempty keys up to 128 and 256 bytes respectively and at most 1024 quotes per call.
Only unambiguous positions returned by the same successful call can receive a quote. Positions
without quotes keep their existing interpretation.

During `reader.read`, `venue.hold` and `venue.report` optionally supply what a trading venue
says about the wallet's account there: holdings by the venue's own instrument (venue, symbol,
settlement) and account equity in the account's currency. They are separate from `position`,
whose contracts and assets are on-chain identities; a reader of an off-chain venue may return
no positions at all. Amounts are exact decimal strings. The host keeps at most 1024 facts of
a successful call and refuses (`false`) an empty or long name, an amount that is not a plain
decimal, and a second report of the same (venue, account, currency).

A `perp` position names its market the same way: `venue.hold-position(contract, id, holding)`
ties one holding to the returned position with that contract and id, so a market needs no token
of its own. Prices, margin and profit are in the instrument's settlement; the notional is size
times entry. What `hold` refuses is refused here, with the key limits of `quotes.set`, and only
a single `perp` position of the same successful call can receive one. The position's legs keep
the token amounts the wallet can get back, such as its collateral.

`facts.set` states more about a position by its contract and optional id: what an asset earns or
costs in a year, a pool's fee, when a claim was asked for, what a share is worth, and a vault's
size, payable amount, fee, manager and backing. Every fact is optional and the host shows what it
gets. `facts.wanted()` says what the host wants. `position` is the normal read, where a reader
states only what its own calls already answer. `share` asks for the `share` fact of each item
alone, at a past block, whether the wallet holds it or not; the host turns two of them into a
yearly yield. `about` is one opened position, where slower reads are fine. In `share` and `about`
the returned positions are ignored. The host keeps 1024 facts of a successful call and refuses
(`false`) an empty or long name and a number that is not a plain decimal.

**The batch rule.** Every `evm-read` counts against the call's chain reads (32 by default,
128 at most). A reader reads in rounds and sends each round as one batch: the SDK's
`portfolio::Batch` encodes it as one Multicall3 `aggregate3` `eth_call` (Multicall3 at
`0xcA11bde05977b3631167028862bE2a173976CA11` on every chain the host serves), which counts as
one read whatever it carries; a revert fails only its own entry. A batch of one is a plain
`eth_call`. Inside a multicall `msg.sender` is Multicall3, so a view that depends on the caller
is read alone. Measured on the spike's fixtures: every wallet read in at most 3 counted reads
(an Ethereum Aave market alone is 71 unbatched).

### 2b. Guards

A guard is the package's own check of a call to its contracts, for what the rules in
`aomi.yaml` cannot say. The world `guarded-package` is `package` plus the exported interfaces
`guard` and `wrap` (§2c); `package!` always builds it. A component built before 2.6 has no guards and still
loads. `calls.<label>.guard` names the guard of a contract, and packing and publishing refuse a
name the component does not export.

`guard.names() -> list<string>`: the guards, by the names `aomi.yaml` uses.

`guard.check(guard, call) -> result<report, tool-error>`. `call` is all a guard sees: the EVM
call or the whole Solana transaction (`at` marks the instructions that name the guard), the
signing wallet, the person's other wallets, the host's time, and the `quote`: the reply of the
HTTP request the transaction rests on (`prepared-tx.evidence`), with the unsigned Solana
transactions for this wallet found in it.

It runs on every EVM call to the contract, also of a function `functions` does not list. Such a
function counts as checked only where the guard sets `says`; without it the call waits for the
person. On Solana it runs only when the transaction has an instruction the contract lists.

`report` holds `findings` (`block`: an agent does not make this call on its own; `warn`: it is
told), `gaps` (what the guard could not make sure of: the call counts as partly covered),
`says` (a few words for the person on what it made sure of; set it only when the whole call is
right) and `known` (Solana: the positions of other instructions whose recipient it knows). An
error, or a guard that cannot run, means the call waits for the person.

**A guard is a pure function of `call`.** It runs on its own engine, apart from tools, with every
import cut: HTTP, chain reads, secrets and clocks trap, the environment is empty and the hash
seed is fixed. It has 64 MiB of memory and about a tenth of a second of work (counted in
instructions, so the same everywhere); a report has at most 64 findings, 64 gaps and 64 known
positions, 300 characters a line and 80 for `says`. The host runs it when the transaction is
prepared, so an agent can fix its mistake, and again right before signing.

### 2c. Calls that carry other calls

A tool can put steps that other packages prepared into one EVM call. Its package exports `wrap`, so
the host can open that call and check each step with the rules of the package it belongs to. In the
SDK: `aomi_sdk::wrap::Wrap`, listed in `package!`. A component built before 2.7 has no `wrap` and
still loads.

`wrap.tools() -> list<string>`: the tools whose calls the package opens. Nothing else marks them.
For these tools the host fills two arguments, whatever the caller wrote there:

- `steps`: the caller names prepared steps in order (`["call:1", "call:2"]`). The host replaces each
  EVM name with the prepared call, `{ chain_id, to, value, data }` (`value` a decimal string, `data`
  hex). Names of Solana instructions (`ix:1`) stay: the tool puts them in its own instruction list,
  the host resolves them there and reads the list as it is, so Solana needs no `wrap`.
- `route`: how this wallet can make such a call. The host decides it; the tool leaves it out of its
  schema. `{ "general": { "manager": address } }`: the wallet is a contract, and `manager` carries
  out its signed permissions. `{ "app": name }`: the helper of that app acts for the wallet.
  `{ "solana": { "borrower": address } }`: the key that signs first. `{ "none": reason }`: not
  possible; the tool returns the reason and stages nothing.

`wrap.open(tool, call, wallet) -> result<opened, tool-error>`. `steps` are the calls `wallet` itself
makes inside, all of them and in order. `delegate` is who brings them, when that needs the wallet's
signed permission. The host makes that permission from the opened steps; the package never says what
is signed.

`wrap.seal(tool, call, wallet, context) -> result<evm-call, tool-error>` puts the finished permission
in its place and redoes what depends on it. The tool stages its call with an empty permission, and
such a call must fail on chain. A sealed call takes another permission in place of the first. The
host refuses a sealed call that goes elsewhere, sends another value or opens to anything else.

Both are pure functions with a guard's limits (§2b), and a call carries 1 to 64 steps. A call that
cannot be read completely is an error, bytes left over included, never a partial list. An empty list
is an error too, and the host refuses it: it does not mean that nothing is inside. A call its
host did not open counts as unchecked.

## 3. Outcomes

**`data { value, attachments }`.** `value` reaches the model as the tool result, or the
channel for a direct tool. The host redacts secret values and replaces each attachment with
`{id, type, caption}`. Do not use a top-level `error` key for success; return a `tool-error`.

**`prepared { summary, txs, failure-rules }`** (SDK: `Outcome::stage(summary).tx(StageTx)`).
Each `prepared-tx` names its staging lane (`evm-stage-tx`, `svm-stage-ix`, `svm-stage-tx`),
that lane's arguments, an optional `evidence` (the sequence number of one of this call's HTTP
records, §6) and an optional `follow-up` (a `continuation` tool of the same package to call
after the transaction). The host checks that the family is declared in
`permissions.transactions` and every chain is in `ctx.chains`, adds its own bookkeeping, and
guards assess every leg. A package may not set `prepared`, `routed_plan_id`, `wallet_id`,
evidence bodies, or `broadcaster` — except `"broadcaster": "venue"` when paired with a `follow-up`
on a transaction staging lane (`prepared_field_forbidden`); a family not declared is
`prepared_not_declared`; a bad evidence reference is `evidence_invalid`.

**`sign { summary, request, then }`** (SDK: `Outcome::sign(summary, request).then(tool, note,
&state)`). `request` is EIP-712 typed data, an EVM personal message or a Solana message, each
with a description. The host checks it against `permissions.signatures`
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
| `secrets.hmac-sha256` | slot, message → 32-byte MAC | slot has `hmac: true`; key decoded per `encoding` | 64 KiB message |
| `secrets.reveal` | slot → string | `owner: builder` and `reveal: true`; the value joins redaction | — |
| `chain.evm-read` | chain-id, view, method, params → { result, at } | method allowlist (WIT); chain in `ctx.chains`; block parameter `latest` or absent; `staged` ids exist, are unique, on this chain, of a wallet in scope | 32 reads, 1 MiB each |
| `chain.svm-read` | cluster, method, params → { result, at } | method allowlist; cluster in `ctx.chains`; latest only | shares the 32 |
| `simulation.run` | { chain-id, from, prefix, calls ≤ 16, reads ≤ 16 } → { block, block-hash, calls, reads } | chain allowed; `from` an EVM wallet in scope; prefix as `staged`; isolated fork, no faucet, nothing kept | 4 runs |
| `log.emit` | level, message | redacted; tagged with package, release and call | 64 lines × 1 KiB |
| `continuation.signed-transaction` | — → `option<string>` | call has a resolved continuation; returns signed tx payload only for a venue-broadcast commit awaiting broadcast | — |
| `trace.set` | summary | redacted against every secret the call touched; the last one is kept, none on an error (§18) | 8 tags, 16 details, 256-byte strings |
| `wasi:http` | standard | §6 | 16 requests, 8 MiB of replies |
| clocks, random | standard WASI | real wall and monotonic clocks, host CSPRNG | — |

A Multicall3 `aggregate3` sent through `evm-read` is one `eth_call` and one read (§2a).

EVM views: `latest`, `block(n)` (never falls back), and `staged(ids)`: latest after replaying
this thread's staged transactions in order. An unknown method is `chain_method_not_allowed`; a
view the method cannot serve is `view_unsupported`.

The WASI imports the world names (`wasi:*@0.2.12`) are part of the contract's major: a host
serving 1.x links exactly that set (§15).

## 6. Secrets and HTTP

**Slots** (`permissions.secrets`): `name`, `owner: builder | person`, `description`, `required`,
`hosts` (the hosts it may reach), and exactly one use: `header` (with an optional
`format: "Bearer {}"`), `query`, `hmac: true` (with `encoding: utf8 | base64`), or
`reveal: true` (builder slots only). Injection happens on every request to a listed host when
the slot has a value, after the HTTP record is taken, so values never enter the record. A
required person slot in a `public` chat fails the call with `continue_in_dm`.

**Allowed hosts.** `permissions.http` hosts are exact names: HTTPS on port 443, no wildcards. A request
to an unlisted host fails with `http_host_not_allowed` before any connection. Resolved addresses
must be public. Redirects are refused with `http_redirect_refused`; the 3xx reply is still
recorded.

**Reader requests.** `permissions.readers` lists, by reader, the exact requests it may send:

```yaml
permissions:
  http: [api.venue.xyz]
  readers:
    account:
      - host: api.venue.xyz
        method: POST            # or GET
        path: /info             # segments may be {account} or {any}
        query: {}               # field: account | any | [allowed values]
        body: { type: [accountState], user: account }
        as_of: { ms: /time }    # or { s: … }: where the reply says its own time
    onchain: []                 # no HTTP
```

With a list, a reader left out sends no HTTP. Every query and top-level body field of a request
must be named; `account` is required and must be the wallet the host reads for (an EVM address
compares without case, a Solana one exactly), a list is required and must hold the value, `any`
is optional. A repeated field, another method, a body above 64 KiB or a request in `confirm`
that needs the account is refused (`http_not_granted`, or `http_limit` for the size). A POST lists the allowed
values of at least one body field. The package's own headers are dropped. A package with `http`
and no `readers` keeps its readers for the host's own portfolio; an agent's own code cannot
run them. The list is part of the capability envelope.

**Pacing** (a `permissions.http` entry written as a map): `host`, `rate: <n>/<duration>`, `burst`, `weights`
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

One format everywhere (contract 2): each package folder has an `aomi.yaml` that starts with
`package:`, and the project root has an `aomi.yaml` that starts with `project:` (a file with
both is refused). The root holds `project: { publisher }`, `packages:` (the package folders, a
list of paths) and `agents:` (each agent: `name`, `display_name`, `voice`, `chains`,
`packages` and `defaults` with their `@range` pins, `exclude`, `extends`, `model_cost`,
`audience`, `user_token_key`, `allowed_origins`, `wallet_rules`, `telegram`, `shortcuts`,
`subagents`, `read_only`), with the same YAML rules and strict keys as a package. An
`aomi.toml` anywhere, root or package, is refused with the converter's name:
`aomi-build-core migrate <dir>` (`aomi build migrate`) converts a root and every package
under it in one pass (a package: its `onchain.toml`, the `contracts!()` line and
`[tools.<name>]` into each Tool's `WRITES` and `ICON`), and proves the parsed project
identical and each compiled `descriptor.json` byte-identical. The JSON Schema
is `spec/aomi.schema.json`, and `docs/aomi-yaml-reference.mdx` is every field of it as a page. YAML rules: one document; addresses are quoted strings (an unquoted
`0x…` is refused); keys are unique; no anchors, aliases or tags.

| Section | Req. | Holds |
|---|---|---|
| `package` | yes | `name` (`[a-z0-9-]`, the tool prefix), `display_name`, `description`, `version` (semver, the same version is never published twice), `engine` (a Cargo range over `aomi:package` versions, `^2.0`); optional `chains`, `icon`, `tags`, `skills` (`{ id, path, description }`), `guards` (path of `guards.json`, until guards move into `calls`) |
| `contracts` | no | per label (`[a-z0-9-]`): `name`, `abi` or `idl` (path; `abi/<label>.json` / `idl/<label>.json` when left out), `icon`, and either `addresses` (by chain name) or `claim` (exactly one of `address` (a `label.function` returning `address[]`, or addresses by chain), `parent` (+ `confirm`, a function of the parent taking an address and returning bool), `nft`, `account { program, type, owner }`, `api: rust`), whose `uses` (`publisher/package@range`) lets another package's reader read it |
| `tokens` | no | per label: a reference (`publisher/package:name`; a bare `publisher/package` only for a contract label of the same name, matched by address) or a definition (`address` unless a contract of the same label has it, `symbol`, `name`, `decimals` (one number or one per chain; required, held to the chain when the release is approved), `underlying`, `price`: `market` \| `{ market: id }` \| `{ rate }` (needs `underlying`) \| `{ oracle }`, `icon`, `tags`, `alias`). Every token fact compiles into its label's `descriptor.json` entry (`token`), so the release's envelope binds it. A native coin is a label whose every address is `native` (below) |
| `calls` | no | per contract label: `functions` (function → rule; `{}` is no rule), `warn`, `titles`, `spender` (`true`, ERC-20 labels, or by standard), `payable`, `guard` (a Rust guard of the package, §2b); or `same_as: <label>` alone, which takes all of these from another label under `calls` |
| `portfolio` | no | `watch`: contract label → event → exactly one of `position`, `holder`, `range: [a, b]`, each an argument of the event |
| `permissions` | no | `http` (host names, or `{ host, rate, burst, weights, max_wait, skip_with }`), `secrets` (§6), `limits` (§9), `transactions` (`evm`, `svm`), `signatures` |
| `parts` | no | named versions of a protocol: `name`, `skill`, `contracts`, `tokens`, `calls`, `portfolio`, read into the sections above; labels stay unique across parts |
| `uses` | no | `publisher/package:part@range`: that part's reader reads this package's claimed contracts |
| `wallet` | no | the managed wallet (§16, 2.3.0) |

**`calls` and `claim`.** `calls` cannot guard a contract found by a `claim` rule. A guard row belongs
to a chain and an address, and a claimed contract has none in the file: its `calls` compile and give
call types, but produce no row and no line in the agent's guidance. Give the contract `addresses` to
guard it.

**One rule for similar contracts.** `calls.<label>: { same_as: <other label> }` gives a contract
every rule of another one. It is resolved while `aomi.yaml` is read, so the descriptor, the guards
and the envelope hold the rules under both labels as if written twice. No other key goes beside it,
the label it names must have an entry under `calls` with its own `functions`, and each contract's
own interface must have those functions. It needs no `engine` minor (nothing of `aomi:package`
changes); a host built before it refuses the key.

```yaml
calls:
  core:
    functions: { supply: { onBehalfOf: $wallet }, withdraw: { to: $wallet } }
  prime: { same_as: core }
```

**Native coins.** The token registry (`aomi/tokens`) declares every served chain's native coin
as data: a `contracts` label whose addresses are all the literal `native` (the asset key
holdings use, on EVM and Solana alike; not EIP-7528's `0xEeee…`), and its `tokens` definition
of the same label with `symbol`, `name`, `decimals`, `icon` (required) and its market price id
as `price: { market: <id> }` (none for a testnet coin). An optional `alias` names the token whose
addresses hold the same balance (Arc's USDC at `0x3600…`, 6 decimals), which must have an
address on each of the native coin's chains. A package that declares any native coin serves
each chain of its `chains` with exactly one; the host reads natives from the live registry
release only.

```yaml
contracts:
  eth:
    addresses: { ethereum: native, base: native }
  usdc-native:
    addresses: { arc: native }
  usdc-arc:
    addresses: { arc: "0x3600000000000000000000000000000000000000" }
tokens:
  eth: { symbol: ETH, name: Ether, decimals: 18, price: { market: "coingecko:ethereum" }, icon: icons/eth.svg }
  usdc-native: { symbol: USDC, name: USD Coin, decimals: 18, price: { market: "coingecko:usd-coin" }, icon: icons/usdc.svg, alias: usdc-arc }
  usdc-arc: { symbol: USDC, name: USD Coin, decimals: 6, icon: icons/usdc.svg }
```

```yaml
package:
  name: price
  display_name: Price
  description: Token prices from DefiLlama.
  version: 1.4.0
  engine: ^2.0
permissions:
  http: [coins.llama.fi]
```

The build refuses (each with the key path): an unknown key (naming where a 1.x key went); an
unquoted address; a contract with neither or both of `addresses` and `claim`, or two claim
rules; `same_as` beside another key, or naming a label without
`functions` of its own; a claim function missing from the named contract's ABI or of the wrong shape, or on a
contract without a fixed address; a token definition without an address; a price with zero
or two methods, or `rate` without `underlying`; a watched event or argument not in the ABI;
`api: rust` without an `http` host; `uses` without a claimed contract or a version range; a `native` address
beside a real one, or on an entry with an interface, writes or no token definition; a native
coin without an icon, priced other than by `{ market: id }`, or with an `alias` that is not a
token at an address on each of its chains, and an `alias` on any other token; a chain of a
natives-declaring package's `chains` with no native coin, or two; and, at the release check, a
claim rule while the component describes no reader.

**Provenance.** Packing adds a generated member, `provenance.json`: the packer's version (and
source revision), the SDK version the component was built with, the `aomi:package` interfaces
it imports, and the bundle format. A folder file of that name is not packed.

## 9. Limits, errors and runtime guarantees

| Limit | Default | Max (via `permissions.limits`) |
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
| `http_host_not_allowed`, `http_not_granted`, `http_redirect_refused`, `http_limit`, `http_paced` | §6 |
| `chain_not_allowed`, `chain_method_not_allowed`, `view_unsupported`, `chain_read_limit`, `chain_read_failed` | §5 |
| `secret_missing`, `secret_not_revealable`, `continue_in_dm` | §6 |
| `prepared_not_declared`, `prepared_field_forbidden`, `evidence_invalid`, `sign_not_declared` | §3; `managed-wallet` without a `wallet`, or where it is refused (§16, 2.3.0) |
| `continuation_invalid` | §4 |
| `package_off` | the package is not on in this chat |
| `package_unavailable` | the release could not be loaded this call; try again later |
| `contract_mismatch` | component and host majors differ |
| any `tool-error.code` | the package's own |

Codes a release can be refused with at pack or publish (`aomi_spec::RejectionCode`):

| Code | When |
|---|---|
| `bundle_invalid`, `manifest_invalid`, `too_large` | the bundle or `aomi.yaml` |
| `not_a_component`, `compile_too_slow`, `tools_invalid`, `contract_mismatch` | the component and its `describe()` |
| `version_invalid` | `package.version` missing, not semver, or with build metadata |
| `engine_invalid` | `package.engine` missing or not a range |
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
// §18: Outcome::data(..).trace(Trace::new().chain("base").token("USDC")).
// A continuation tool sets `const CONTINUATION: bool = true` and reads `ctx.continuation::<State>()`.
aomi_sdk::package!(Quote);
```

`aomi_sdk::package!` takes one flat list of tools, readers and guards, told apart by the trait each
implements (an entry that is two of them, or none, does not compile); it also generates the
contract types of `generated/descriptor.json` (1.x's separate `contracts!()`), and marks the
component with the SDK version, which packing records in `provenance.json`.

```rust
use aomi_sdk::portfolio::{Portfolio, Position, ReadCtx, Vault, Wallet};
pub struct Vaults;
impl Portfolio for Vaults {
    const NAME: &'static str = "vaults";
    type Item = Address;                             // or Nft, Account, Market
    async fn read(vaults: Vec<Address>, wallet: &Wallet, ctx: &ReadCtx) -> Result<Vec<Position>> {
        let account = wallet.evm()?;
        let mut batch = ctx.batch();                 // one counted read per round (§2a)
        let shares: Vec<_> = vaults.iter().map(|v| batch.add(*v, &vault::balanceOfCall { account })).collect();
        let r = batch.run().await?;
        vaults.iter().zip(shares).map(|(v, s)| Ok(Vault::new(*v).shares(r.get(s)?).into())).collect()
    }
}
aomi_sdk::package!(Quote, Vaults);
```

```rust
use aomi_sdk::guard::{Call, Guard, Report};
pub struct Router;                                   // `calls.router.guard: router`
impl Guard for Router {
    const NAME: &'static str = "router";
    fn check(call: &Call, report: &mut Report) -> Result<()> {
        let swap = call.evm()?.decode::<router::swapCall>()?;
        report.wallet(call, swap.to, "The swap's recipient");
        report.says("Paid to your wallet");
        Ok(())
    }
}
aomi_sdk::package!(Quote, Vaults, Router);
```

`GuardExt::report(&call)` runs one in a package's own tests.

```rust
use aomi_sdk::wrap::{EvmCall, Opened, Wrap};
pub struct Batch;
impl Wrap for Batch {
    type Tool = RunTogether;                         // its `steps` and `route` come from the host
    fn open(call: &EvmCall, wallet: &str) -> Result<Opened> { /* .. */ }
    fn seal(call: &EvmCall, wallet: &str, context: &[u8]) -> Result<EvmCall> { /* .. */ }
}
aomi_sdk::package!(RunTogether, Batch);
```

## 11. Port check

Dropped: it described porting the apps that preceded packages.

## 12. Decisions

Settled for 1.0.0: guests get no account id; routed returns are gone (staging only stages);
per-person package settings are not in the call context; a swap fee key is a builder slot with
`reveal: true`, not a host function.

## 13. Not verified

Nothing listed for 1.0.0.

## 14. Versions

- The WIT package is `aomi:package@MAJOR.MINOR.PATCH`. A component imports each interface it
  uses at the version it was built with, e.g. `aomi:package/chain@2.0.0`. An interface the code
  never calls is not imported; `types` always is.
- `package.engine` is the range of `aomi:package` versions the author accepts. Packing and
  publishing read the component's imports and refuse any outside `engine`
  (`engine_mismatch`) or outside what the host serves (`engine_unsupported`). A text-only
  package imports nothing; its `engine` must still admit a served major.
- The host serves the versions in `aomi_sandbox::SERVED` (today `["2.7.0"]`): an import is
  served when an entry of the same major is at or above it. The runtime checks each stored
  release the same way before loading it (`aomi_spec::version::check_stored`).
- `provenance.json` records the rest: the packer's version, the SDK version and the imported
  interfaces.
- `package.version` is the package's own semver, independent of the contract's. Agents name
  packages by range (`alice/price@^1.4`, default `^<major of the live release>`); a tool rename
  or removal is a major bump of the package.

## 15. Compatibility rules

- **2.x may only add**: a new interface; a new function in an existing interface; new types used
  only by those. Each addition bumps the minor. A component that uses an addition imports the
  new minor, and an older host refuses it (`engine_unsupported`). Existing components link
  unchanged (wasmtime matches semver-compatible imports).
- **Patch**: comments and documentation only.
- **Anything else is a new major**: renaming or removing a function, interface, type, field or
  case; changing a signature, record, variant or enum (adding a case to `outcome` or
  `position-kind` included); changing what an existing call means or refuses.
- **1.x → 2.0 was one coordinated cut** (10 Dec 2026), not served side by side: the host
  serves `2.0.0` only, every package is converted (`migrate`) and republished once, and a 1.x
  release does not open after the host deploys. There is no alias, shim or dual read. A later
  major decides again, in this file, whether it is a cut or served beside the one before (a
  second binding module, `SERVED` with both, the `describe()` check per major).
- **Host-side limits** (§9) tighten only with a dated note in this file and a release in which
  packages that exceed them were told first.

## 16. Changelog

- **2.7.0** (31 Dec 2026) adds the exported `wrap` interface: calls that carry other calls (§2c).
  Existing 2.0 to 2.6 imports and the 2.6 `guard` export remain served unchanged.
- **2.6.0** (31 Dec 2026) adds the exported `guard` interface and the world `guarded-package` (§2b).
  Existing 2.0 to 2.5 imports remain served unchanged.
- **2.5.0** (30 Dec 2026) adds the optional `facts` import (§2a). Existing 2.0 to 2.4 imports
  remain served unchanged.
- **2.4.0** (28 Dec 2026) adds `venue.hold-position` (§2a). Existing 2.0 to 2.3 imports remain
  served unchanged, including perp quotes and `long` and `short` legs.
- **2.3.0** (26 Dec 2026) combines the 2.2.0 `venue` / `permissions.readers` additions and the
  optional `managed-wallet` / `@service` additions into one served minor (§2a, §6, §15). Existing
  2.0, 2.1 and 2.2 imports remain served unchanged. A package with a declared
  wallet may ask for the public binding of the selected owner. The host checks
  the package identity, tool, network, account and purpose on every call.
  Only an explicit connect can reserve a key. Lookup cannot create one.
  The binding holds a generation, monotonic sequence and opaque public attributes.
  The host invokes the reserved `@service` entry independently of model tools.
  Only that isolated call has a request channel: `managed-wallet.request` from a
  tool, a reader or `describe` is `sign_not_declared`. A reader has no managed
  wallet at all: `managed-wallet.resolve` there is `sign_not_declared` for every
  purpose, lookup included, and the host's wallet code is not asked. The wallet envelope covers
  the exact release digest. Changed code requires fresh operator approval.
  Signing still requires a validated sign outcome and a matching generation.
  A missing declaration returns sign_not_declared. Hosts without a binding
  may answer lookup with none. Hosts without a provider must refuse writes.
  Disabled covers local disconnect while a remote revocation is pending.
  A retired binding is absent on subsequent lookups.
  The verification envelope binds wallet access. Adding a wallet or moving
  from Ask-only to optional Instant requires fresh approval. Packages without
  a wallet keep their previous envelope hash. The native fixture host returns
  no binding on a declared lookup and records refusals even if caught.
- **2.2.0** (26 Dec 2026) adds the optional `venue` import and `permissions.readers` (§2a, §6).
- **2.1.0** (20 Dec 2026) adds the optional typed quotes import (§2a).
- **2.0.0** (10 Dec 2026, one cut, §15): the read-only door (§2a): exported interface `reader`
  (`confirm`, `discover`, `read`), `manifest.readers`, `read-context`, nine position kinds, legs and tick
  ranges, four item shapes; tool-def `writes` and `icon`; the batch rule (Multicall3, one read).
  The package manifest and the project root are `aomi.yaml` (§8; `package:` vs `project:`).
  `chain.evm-read-many`, tried in the spike, is not
  in 2.0.
  It also carries the `trace` interface (§18) of the 1.2 line; every component with a tool
  imports it.
- **1.1.0** (7 Dec 2026): added `continuation.signed-transaction` for venue-broadcast continuations, and permitted `"broadcaster": "venue"` on prepared transaction legs that carry a `follow-up`.
- **1.0.0** (2 Dec 2026): the first frozen version.
- **1.1.0** (7 Dec 2026): `continuation.signed-transaction` for venue-broadcast continuations,
  and `"broadcaster": "venue"` on prepared transaction legs that carry a `follow-up`. Names,
  interfaces and tokens (§17): `[package] onchain`, `[onchain.<label>]` `name`, `icon`,
  `interface`, `token`, and `[tools.<name>] icon`; a manifest using any of them needs
  `engine = "^1.1"`. Components built for 1.0 link unchanged. 1.0's write titles are gone: the
  model words every title.
- **1.2.0** (8 Dec 2026): the `trace` interface (§18). A component that calls `trace.set`
  imports 1.2.0 and needs `engine = "^1.2"`; components built for 1.0 and 1.1 link unchanged.

## 17. Names, interfaces and tokens

The model words every title a person sees: a trace row is its tool call's topic, a signing card
the staged transaction's description. A package names its contracts and tokens, which the host
shows beside those titles and falls back to (the contract's `name`, else the package's). A skill
may guide the wording in prose.

| Key | Meaning |
|---|---|
| `contracts.<label>.name` | the contract's name a person sees (`"Aave pool"`); without it a package with several contracts shows their addresses |
| `contracts.<label>.icon` | path of an SVG (icons, below); the package icon when unset |
| `contracts.<label>.abi`, `contracts.<label>.idl` | the ABI or IDL when not `abi/<label>.json` (`idl/<label>.json` on Solana): a `.json` path in the package, which entries may share |
| `calls.<label>.titles` | function → at most 48 characters on one line that start with a word; `{arg}` names an address argument. Checked when the package is built and kept in `descriptor.json`; the host shows the model's title, not this one |
| `tokens.<label>: aomi/tokens` | a token Aomi's token registry package names, matched by the address of the contract with this label; symbol, name, decimals, icon and tags come from there |
| `tokens.<label>: { symbol, name, decimals, … }` | a token the package's protocol issues (the other keys are in §8): symbol 1 to 16 ASCII letters, digits or `. _ + $ -`; name 1 to 40 characters on one line without surrounding spaces or control characters; `decimals` one number or one per chain of its addresses, at most 36; `underlying` the label of the token it is a claim on; `tags` any of `usd-stable`, `policy`, `wrapped`, `bridged`, or `debt` alone with `underlying` |

Whether a declared token shows as a ticker is the host's decision: Aomi's registry first, then a
verified release's own declarations, of whose tags only `debt` counts. The release check holds
token entries against the live verified `aomi/tokens` release (locally `aomi-build-core check
--registry <bundle>`). It refuses a `tokens.<label>: aomi/tokens` entry at an address the registry
does not have, and an own token at an address it does have: refer to that one instead. The
registry's own release is not held against itself.

**Signing review.** `Descriptor::review` (EVM) and `review_ix` (Solana) give the host the
decoded call for the review card's details: the function with its named arguments, addresses as
their labels or `wallet`, integers in base units, any native value; a Solana instruction whose
arguments do not decode shows their raw bytes.

**Icons.** Every icon (package, contract, token, tool) is an `.svg` of at most 32 KB with a square
`viewBox` that draws in `currentColor` or `none` only. `script`, `foreignObject`, `image` and
`style` elements, event attributes, CSS escapes, DOCTYPE and ENTITY declarations, and an `href` or
`url()` that leaves the file are refused.

## 18. Trace summaries

`trace.set(summary)` lets a package describe its call in the person's trace: a glyph,
up to 8 tags (`chain`, `token`, `quoted`, `text`, `market`, `count`, `address`, `status`) and
up to 16 detail lines. It is a hint the host checks, never a result:

- The host resolves every chain, token and address itself. A token symbol shows a token mark
  only when the host vouches for that token on that chain; otherwise it is plain text.
  Unknown chains and glyphs are dropped.
- A package never sets amounts a transaction moves (the host derives them from simulation),
  wallets, another brand's mark or a title (§17). `quoted` is the venue's own quote
  (`reported`: a fill), never the moved amount.
- The host sanitizes and shortens every string and decides what applies: on `prepared` and
  `sign` outcomes only details; the glyph only on reads; direct tools ignore it.

The sandbox keeps the last summary of a call that returns an outcome, with at most 8 tags and
16 details, and hands it to the host beside the outcome (`CallOutput.trace`). Every string is
first redacted against every secret the call touched (injected, signed with or revealed), then
cut to 256 bytes; a `quoted` amount longer than that drops its tag instead. A call that ends in
an error or a refusal has none.

In the SDK it is `Outcome::trace(Trace)`, set only when the tool returns the outcome without an
error. A component with tools imports `trace`, whether or not one sets a summary. A fixture's
`trace` field is the summary a case must set (the host's JSON form, after the caps); absent, the
case must set none.
