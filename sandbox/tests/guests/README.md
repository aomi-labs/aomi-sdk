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

`../fixtures/abuse-1.1.wasm` is the guest before `trace`, built against `aomi:package@1.1.0` at
aomi-sdk commit `a04cc2d`; it proves a 1.1 component still runs.

`../fixtures/hello_reader.wasm` and `keyed_header.wasm` (with their `*.aomi.toml`) are the
aomi-sdk examples `sdk/examples/hello-reader` and `keyed-header` at aomi-sdk commit `539e35e`.
Rebuild: `cargo build -p <example> --target wasm32-wasip2 --release`, then copy `<example>.wasm` and the example's `aomi.toml`.
