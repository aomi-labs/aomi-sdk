# Test guests

`abuse/` (package `sandbox-abuse-guest`) is a hostile package that calls the raw
`aomi:package` WIT through `wit-bindgen` 0.63, with no SDK. Its tool name picks the
behaviour (`loop`, `memory`, `big`, `get`, `get_all`, `prepared_big`, `hmac`,
`reveal`, `evm_read`, `trace`, and the direct tool `card`, which answers text, a button and a PNG).
It is a member of the aomi-sdk workspace.

The tests load the committed builds in `../fixtures/`. Rebuild the affected variants after changing
the guest or `wit/`, from the aomi-sdk checkout:

```sh
cargo build -p sandbox-abuse-guest --target wasm32-wasip2 --release
# copy target/wasm32-wasip2/release/sandbox_abuse_guest.wasm to sandbox/tests/fixtures/abuse.wasm

cargo build -p sandbox-abuse-guest --target wasm32-wasip2 --release --features wrong-contract
# copy the same file to sandbox/tests/fixtures/abuse-contract2.wasm

cargo build -p sandbox-abuse-guest --target wasm32-wasip2 --release --features bad-manifest
# copy the same file to sandbox/tests/fixtures/abuse-bad-manifest.wasm

cargo build -p sandbox-abuse-guest --target wasm32-wasip2 --release --features describe-http
# copy the same file to sandbox/tests/fixtures/describe-http.wasm
```

`svm-reader/` (package `sandbox-svm-reader-guest`) is a position reader built with aomi-sdk's
`svm` feature alone (no EVM), with a perp that names its market and facts about a position (contract 2.5). Rebuild it after changing the SDK's reader glue or `wit/`:

```sh
cargo build -p sandbox-svm-reader-guest --target wasm32-wasip2 --release
# copy target/wasm32-wasip2/release/sandbox_svm_reader_guest.wasm to sandbox/tests/fixtures/svm_reader.wasm
```

`venue-reader/` (package `sandbox-venue-reader-guest`) reads an off-chain venue: each item is a
request the test picks, so it can try what its grants refuse. It reports venue holdings and equity.

```sh
cargo build -p sandbox-venue-reader-guest --target wasm32-wasip2 --release
# copy target/wasm32-wasip2/release/sandbox_venue_reader_guest.wasm to sandbox/tests/fixtures/venue_reader.wasm
```

The committed `venue_reader.wasm` is a contract 2.2 build and also proves that a 2.2 component
still loads. Keep a 2.2 build when you rebuild it for a newer contract.

`wallet/` (package `sandbox-wallet-guest`) declares a managed wallet and tries its imports from a
tool, a reader and the service handler (contract 2.3).

```sh
cargo build -p sandbox-wallet-guest --target wasm32-wasip2 --release
# copy target/wasm32-wasip2/release/sandbox_wallet_guest.wasm to sandbox/tests/fixtures/wallet.wasm
```

`guards/` (package `sandbox-guards-guest`) holds guards: one that checks a swap, and ones that try
what a guard may not do. It also opens and seals calls that carry other calls, rightly and wrongly.
`../fixtures/guards-2.6.wasm` is its contract 2.6 build and proves that one still runs; keep it.

```sh
cargo build -p sandbox-guards-guest --target wasm32-wasip2 --release
# copy target/wasm32-wasip2/release/sandbox_guards_guest.wasm to sandbox/tests/fixtures/guards.wasm
```

`../fixtures/hello_reader.wasm` and `keyed_header.wasm` (with their `*.aomi.toml`) are the
aomi-sdk examples `sdk/examples/hello-reader` and `keyed-header` as of the reader door with `discover` (contract 2.0).
Rebuild: `cargo build -p <example> --target wasm32-wasip2 --release`, then copy `<example>.wasm` and the example's `aomi.toml`.
