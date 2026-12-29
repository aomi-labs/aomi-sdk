#!/usr/bin/env bash
# Checks the docs examples in examples/ as `aomi build doctor` and
# `aomi build test` do, with this checkout's aomi-build-core: each project
# root passes doctor, each package's committed generated/descriptor.json is
# what `aomi build gen` writes now, and every fixture case passes in the
# sandbox on the package's wasm32-wasip2 component, and each packed release
# records its version, engine and the aomi:package interfaces its component
# imports (provenance.json). `cargo test` runs the same cases natively
# (aomi_sdk::testing::run_fixtures!).
#
#   scripts/examples.sh            # builds aomi-build-core (dev) first
#   AOMI_BUILD_CORE=<path> scripts/examples.sh
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ -z "${AOMI_BUILD_CORE:-}" ]]; then
  cargo build --locked -p aomi-build-core
  AOMI_BUILD_CORE="$PWD/target/debug/aomi-build-core"
fi
core() { "$AOMI_BUILD_CORE" "$@"; }

for root in examples/*/; do
  root="${root%/}"
  echo "doctor $root"
  core doctor "$root" | tee /dev/stderr | grep -q '"ok":true'
done

# Every Rust package of an example project, by folder.
rust=()
for manifest in examples/*/packages/*/Cargo.toml; do
  rust+=("$(dirname "$manifest")")
done

for dir in "${rust[@]}"; do
  if [[ -f "$dir/generated/descriptor.json" ]]; then
    core gen "$dir" >/dev/null
    git diff --exit-code -- "$dir/generated/descriptor.json" \
      || { echo "$dir/generated/descriptor.json is stale: run aomi build gen" >&2; exit 1; }
  fi
done

crates=()
for dir in "${rust[@]}"; do crates+=(-p "$(basename "$dir")"); done
cargo build --locked --release --target wasm32-wasip2 "${crates[@]}" -p hello-reader

# The portfolio examples and evm-lend export readers. Replay the same cases as the
# native tests through the components built above, under their own permissions.
cargo test --locked -p portfolio-examples --test readers -- --ignored

# The provenance each release records: engine, the interfaces its component
# imports, and the SDK version `aomi_sdk::package!` marks it with (none for
# a text-only package).
sdk="$(sed -n 's/^version = "\(.*\)"$/\1/p' sdk/Cargo.toml | head -1)"
chain_reader="[\"^2.0\",[\"aomi:package/chain@2.4.0\",\"aomi:package/types@2.4.0\"],\"$sdk\"]"
chain_tool="[\"^2.0\",[\"aomi:package/chain@2.4.0\",\"aomi:package/trace@2.4.0\",\"aomi:package/types@2.4.0\"],\"$sdk\"]"
declare -A expected=(
  [evm-lend]="$chain_tool"
  [solana-stake]="$chain_tool"
  [aave-v3]="$chain_reader"
  [erc4626]="$chain_reader"
  [uniswap-v2]="$chain_reader"
  [savings-guide]='["^2.0",[],null]'
  [hello-reader]="[\"^2.0\",[\"aomi:package/trace@2.4.0\",\"aomi:package/types@2.4.0\"],\"$sdk\"]"
)
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
provenance() {
  local dir="$1" name; name="$(basename "$1")"
  local wasm=()
  [[ -f "$dir/Cargo.toml" ]] && wasm=(--wasm "target/wasm32-wasip2/release/${name//-/_}.wasm")
  local got
  got="$(core pack "$dir" "${wasm[@]}" --out "$out/$name.tar" | jq -c '[.engine, .provenance.interfaces, .provenance.sdk]')"
  if [[ "$got" != "${expected[$name]:-}" ]]; then
    echo "$dir: provenance $got, expected ${expected[$name]:-(none recorded)}" >&2
    exit 1
  fi
  echo "provenance $dir $got"
}
for dir in examples/*/packages/*/ sdk/examples/hello-reader/; do
  provenance "${dir%/}"
done

for dir in examples/*/packages/*/; do
  dir="${dir%/}"
  name="$(basename "$dir")"
  wasm=()
  [[ -f "$dir/Cargo.toml" ]] && wasm=(--wasm "target/wasm32-wasip2/release/${name//-/_}.wasm")
  echo "test $dir"
  core test "$dir" "${wasm[@]}"
  echo
done
