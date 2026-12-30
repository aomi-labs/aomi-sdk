# aomi-openapi

Generates API clients and tool stubs for Aomi packages from OpenAPI specs. It is not on
crates.io; install it from this repository at the revision Aomi's packages use:

```sh
cargo install --locked --git https://github.com/aomi-labs/aomi-sdk --rev 6bbd16f855dca1c257696fed220833951246138d aomi-openapi
```

The `aomi build` command of the npm CLI is a different tool: it scaffolds, tests and publishes
packages.

```
gen-specs ──▶ gen-client ──▶ gen-tool ──▶ curate ──▶ cargo build
   (1)          (2)            (3)         (4)          (5)
```

Each stage runs on its own; `aomi-openapi new <name>` runs stages 1–3 and 5 and lists the
package in the root `aomi.yaml` (`packages: [packages/<name>]`). Every subcommand
takes the package name; the project root is the nearest folder up with a root `aomi.yaml`
(`project:`), else the Cargo workspace root, or `--root <dir>`. A package listed in the root
`packages:` is found by its `package.name`; any other is `packages/<name>/`.

```
aomi-openapi gen-specs    <name>   # discover or fetch an OpenAPI spec, write YAML
aomi-openapi gen-client   <name>   # OpenAPI YAML → typed Rust client
aomi-openapi gen-tool     <name>   # generated client → package crate with one stub tool per operation
aomi-openapi new          <name>   # gen-specs + gen-client + gen-tool + cargo build, listed in the root
aomi-openapi tighten-spec <name>   # replace additionalProperties: true with schemas inferred from samples
aomi-openapi test-schema  <name>   # check the spec against the live API with Schemathesis
```

## Where files go

The default is **package-local**: the spec, client and tools live in `packages/<name>/`.
With `--shared`, the spec and client are a crate `crates/clients/<name>` named `<name>-client`
that several packages can depend on (for a large API such as an exchange).

`gen-specs`, `gen-client` and `new` are package-local unless `--shared` is passed.
`gen-tool` uses the package-local client when `packages/<name>/src/client/` exists and the
shared crate otherwise; `--shared` forces the shared crate.

A package's `Cargo.toml` takes `aomi-sdk` and `aomi-progenitor-client` from the workspace
(`{ workspace = true }`) when the root `Cargo.toml` declares `aomi-sdk` in
`[workspace.dependencies]`, and otherwise pin both to the git revision of this repository
that `aomi-openapi` was built from (`aomi-sdk = { git = "https://github.com/aomi-labs/aomi-sdk",
rev = "…" }`), as in a project from `aomi build init`: neither crate is on crates.io at
version 8. The switch to registry versions is `SDK_ON_CRATES_IO` in `openapi/src/client/mod.rs`.

```
packages/<name>/openapi.yaml       crates/clients/<name>/openapi.yaml    (1) spec
packages/<name>/src/client/        crates/clients/<name>/src/            (2) client
packages/<name>/{Cargo.toml, aomi.yaml, src/lib.rs, src/tool.rs}      (3) package and stubs
```

## (1) `gen-specs`

Tries, in order: well-known paths on the platform's API origin, the
[APIs.guru](https://apis.guru) directory, and a GitHub search for `openapi.yaml` or
`swagger.json`. `--source` picks one; `--from-url <URL>` fetches a spec directly.

The exit code of `gen-specs` and `new` says how the lookup ended:

| Code | Outcome | Meaning |
|---|---|---|
| `0` | found | the spec was written; for `new`, the package was generated too |
| `3` | not found | every searched source answered and none has a spec |
| `1` | error | a source could not answer, or a later step failed |

A guessed host that does not exist, a 404 or 410, and a page that is not a spec count as an
answer. A timeout, a refused connection, a DNS failure, a 401, 403, 429 or 5xx, a malformed
spec, an incomplete GitHub search and a GitHub match nobody picked do not. The search goes on
to the next source after any of these. A `--from-url` that yields no spec is always an error. Without `GITHUB_TOKEN` the GitHub search
is skipped, so `3` is not proof that the API publishes no spec: the message names what was
searched.

When nothing is found, draft the spec from the platform's docs with the
[`aomi-package`](https://github.com/aomi-labs/product-mono/blob/main/.agents/skills/aomi-package/openapi/guide.md) skill.

## (2) `gen-client`

`openapi.yaml` is the only file you edit. `gen-client` loads it, normalises it in memory so
the generator accepts it, and writes the client. `--preprocessed <path>` also writes the
normalised spec; `diff` it against `openapi.yaml` when generation fails. `--check` writes
nothing and fails if a generated file or manifest entry is out of date.

The 13 normalisation passes, each printing a line when it changes something:

| Pass | What it fixes |
|---|---|
| `downgrade_to_30` | rewrites an `openapi: 3.1.x` header to 3.0.3; the generator reads 3.0 only |
| `fill_missing_operation_ids` | names operations without an `operationId` from method and path |
| `rename_wildcard_content_types` | `*/*` content types become `application/json` |
| `dedupe_success_responses` | keeps one success response type per operation |
| `drop_param_name_collisions` | drops a parameter whose snake_case name equals a path parameter's |
| `drop_multipart_ops` | skips operations with multipart request bodies |
| `force_path_params_required` | marks every path parameter required |
| `stub_missing_schema_refs` | turns a dangling schema `$ref` into a loose object |
| `inject_missing_path_params` | declares `{name}` path placeholders the spec left out |
| `retype_path_params_as_string` | gives untyped path parameters the type `string` |
| `retype_pagination_as_integer` | `limit`, `page`, `offset` and similar become integers |
| `collapse_request_body_to_json` | keeps only the JSON media type of a request body |
| `collapse_response_content_to_json` | keeps only one media type per response |

The client's async methods send through `aomi_sdk::http` and return
`aomi_progenitor_client::ResponseValue<T>`; see [`sdk/README.md`](../sdk/README.md#generated-clients).
`gen-client` adds `aomi-sdk`, `aomi-progenitor-client` and `serde` to the manifests, plus
`chrono`, `uuid` or `regress` when the client uses them, and leaves entries you wrote alone.

## (3) `gen-tool`

Writes `Cargo.toml`, `aomi.yaml` (with the spec's server host under `permissions.http`),
`src/lib.rs` (the `package!` list) and `src/tool.rs` (one stub `Tool` per chosen
operation). It asks which operations to expose; `--all` takes every one. Operations with a
request body, enum or array parameters, a required credential parameter or a non-JSON reply
are skipped with the reason printed: write those tools by hand.

## (4) Curate the tools

The stubs compile but mirror the API, one tool per endpoint. Rewrite `src/tool.rs` into a
small set of tools a user would ask for:

- Verb-led names (`get_token_price`, `quote_swap`); the host prefixes the package name.
- One tool per user goal, even when it calls several endpoints.
- Drop admin, internal and niche endpoints.
- At most about six arguments; compute what can be derived.
- Descriptions that say what the tool really does; the model reads them.

Test the tool logic natively with `aomi_sdk::testing`.

## (5) Build the component

```sh
cargo build -p <name> --target wasm32-wasip2 --release
# target/wasm32-wasip2/release/<name>.wasm
```

## Output schemas

`gen-tool` writes each tool's `output_schema()` from the operation's success response, with the
components it uses. When the spec leaves the reply untyped (`additionalProperties: true`, no schema),
the tool returns it as `{ "data": <reply> }`, because a release needs a structure at the root; tighten
the spec as below and regenerate to name the fields. If you reshape the reply in `src/tool.rs`, change
`output_schema()` with it, or return a type and use `aomi_sdk::output_schema::<T>()`.

## Optional: `tighten-spec` and `test-schema`

Many specs declare reply bodies as `additionalProperties: true`, which gives an untyped
JSON map. Save real replies under `packages/<name>/openapi.samples/` and let `tighten-spec`
infer schemas from them:

```sh
curl ... > packages/<name>/openapi.samples/getQuote.200.json
aomi-openapi tighten-spec <name>             # preview the change
aomi-openapi tighten-spec <name> --in-place
aomi-openapi gen-client <name> --force
```

`test-schema <name> --base-url <url>` runs Schemathesis against the live API to find where the
spec and the API disagree; it prints install instructions when Schemathesis is missing.

## Troubleshooting

| Symptom | Fix |
|---|---|
| `gen-client` fails to generate | Write the normalised spec with `--preprocessed`, find the construct the generator rejects, then fix the spec or add a pass in `openapi/src/spec_load` |
| A stub has a very long tool name | The spec's `operationId` is derived from the path: rename it in the spec or when curating |
| A package does not compile after curating | Compare the call in `tool.rs` with the method's signature in the generated `client.rs` |
