The aomi-sdk example `sdk/examples/hello-reader` (its `aomi.toml`, `icon.svg` and
component) built with aomi-sdk 8 at aomi-sdk commit `028966a`, as an author's
`aomi build pack` builds it. `public_build_loads_on_this_host` packs, checks and
runs it on this checkout's host. Its component predates the SDK mark, so its provenance has no
`sdk`; its `aomi.toml` says `version` and `engine`. Rebuild after a WIT change:
`aomi-dev cargo unified-packages build --manifest-path <aomi-sdk>/Cargo.toml -p hello-reader --target wasm32-wasip2 --release`,
then copy `hello_reader.wasm` here.
