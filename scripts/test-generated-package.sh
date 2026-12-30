#!/usr/bin/env bash
# Generate a package from an author's spec, compile it, and dispatch its tools
# through the sandbox against recorded HTTP exchanges.
set -euo pipefail
cd "$(dirname "$0")/.."
repo="$PWD"
fixture="$repo/openapi/tests/fixtures/prices"
target="$(cargo metadata --locked --no-deps --format-version 1 | jq -r .target_directory)"
cargo build --locked --target-dir "$target" -p aomi-openapi -p aomi-build-core

project="$(mktemp -d)"
trap 'rm -rf "$project"' EXIT
cat > "$project/Cargo.toml" <<TOML
[workspace]
members = ["packages/*"]
resolver = "3"

[workspace.dependencies]
aomi-sdk = { path = "$repo/sdk" }
aomi-progenitor-client = { path = "$repo/progenitor-client" }
TOML
cp Cargo.lock "$project/"
openapi="$target/debug/aomi-openapi"
"$openapi" --root "$project" gen-client prices --shared --spec "$fixture/openapi.yaml"
"$openapi" --root "$project" gen-tool prices --shared --all --spec "$fixture/openapi.yaml"

cargo build --offline --manifest-path "$project/Cargo.toml" --target-dir "$target" \
    --release --target wasm32-wasip2 -p prices
package="$project/packages/prices"
wasm="$target/wasm32-wasip2/release/prices.wasm"
"$target/debug/aomi-build-core" check "$package" --wasm "$wasm" > "$project/check.json"
jq -e '
    .release.tools[] | select(.name == "get_price") |
    .description == "Price of one coin" and .schema.properties.coin.description == "Coin id" and
    (.schema.required | sort) == ["coin", "venue"] and (.schema.properties | has("days")) and
    (.schema | has("x-aomi-output") | not) and .output_schema.required == ["data"]
' "$project/check.json"
# A typed reply is described by the spec's own component.
jq -e '
    .release.tools[] | select(.name == "get_coin").output_schema |
    .["$ref"] == "#/$defs/Coin" and .["$defs"].Coin.required == ["id", "price", "issuer"]
' "$project/check.json"
cp -r "$fixture/fixtures" "$package/"
"$target/debug/aomi-build-core" test "$package" --wasm "$wasm" \
    | jq -e 'if .passed == 3 and .failed == 0 then . else error(tostring) end'
