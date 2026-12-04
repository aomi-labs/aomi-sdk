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

# The provenance each release records: engine, the interfaces its component
# imports, and the SDK version `aomi_sdk::package!` marks it with (none for
# a text-only package).
sdk="$(sed -n 's/^version = "\(.*\)"$/\1/p' sdk/Cargo.toml | head -1)"
declare -A expected=(
  [evm-lend]="[\"^1.1\",[\"aomi:package/chain@1.1.0\",\"aomi:package/types@1.1.0\"],\"$sdk\"]"
  [solana-stake]="[\"^1.1\",[\"aomi:package/chain@1.1.0\",\"aomi:package/types@1.1.0\"],\"$sdk\"]"
  [savings-guide]='["^1.0",[],null]'
  [hello-reader]="[\"^1.0\",[\"aomi:package/types@1.1.0\"],\"$sdk\"]"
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

# `test` holds token entries against an aomi/tokens registry, as publish
# does; `aomi build` fetches it from the Build API. Offline: the one token
# the examples name, mSOL, as the registry lists it.
tokens="$out/tokens"
mkdir -p "$tokens/skills"
echo "Tokens." > "$tokens/skills/tokens.md"
cat > "$tokens/aomi.toml" <<'TOML'
[package]
name = "tokens"
description = "The examples' registry tokens."
version = "1.0.0"
engine = "^1.1"
chains = ["solana"]
skills = [{ id = "tokens", path = "skills/tokens.md", description = "Tokens." }]

[onchain.msol]
address = { solana = "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So" }
token = { symbol = "mSOL", name = "Marinade Staked SOL", decimals = 9 }
TOML

for dir in examples/*/packages/*/; do
  dir="${dir%/}"
  name="$(basename "$dir")"
  wasm=()
  [[ -f "$dir/Cargo.toml" ]] && wasm=(--wasm "target/wasm32-wasip2/release/${name//-/_}.wasm")
  echo "test $dir"
  core test "$dir" "${wasm[@]}" --tokens "$tokens"
  echo
done
