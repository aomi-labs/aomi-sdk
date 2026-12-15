#!/usr/bin/env bash
# Runs real packages' fixture cases natively against this checkout's aomi-sdk
# (feature `testing`), without changing the packages checkout: the named
# packages are copied into a scratch workspace whose `aomi-sdk` is this
# repository's `sdk/`, one `run_fixture!` test is generated per case, and
# `cargo test` runs them.
#
#   scripts/native-fixtures.sh <packages-checkout> <package>... [-- <cargo test args>]
#   scripts/native-fixtures.sh ../packages jupiter uniswap
#
# Packages with path dependencies on other crates of the packages repo are not
# supported. AOMI_NATIVE_FIXTURES_DIR picks the scratch folder (default: a new temp dir).
set -euo pipefail

if [[ $# -lt 2 ]]; then
  sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'
  exit 2
fi

sdk="$(cd "$(dirname "$0")/.." && pwd)/sdk"
packages="$(cd "$1" && pwd)"
shift
names=()
while [[ $# -gt 0 && "$1" != "--" ]]; do
  names+=("$1")
  shift
done
[[ "${1:-}" == "--" ]] && shift

work="${AOMI_NATIVE_FIXTURES_DIR:-$(mktemp -d)}"
mkdir -p "$work/packages"
cp "$packages/Cargo.lock" "$work/" 2>/dev/null || true
cp "$packages/rust-toolchain.toml" "$work/" 2>/dev/null || true

members=""
for name in "${names[@]}"; do
  rm -rf "$work/packages/$name"
  cp -r "$packages/packages/$name" "$work/packages/$name"
  members+="\"packages/$name\", "
  lib="$work/packages/$name/src/lib.rs"
  {
    echo
    echo "#[cfg(test)]"
    echo "mod native_fixtures {"
    for file in "$work/packages/$name"/fixtures/*.json; do
      grep -q '"expect"' "$file" || continue
      case_name="$(basename "$file" .json)"
      id="$(echo "$case_name" | tr -c 'a-zA-Z0-9\n' '_')"
      echo "    #[test]"
      echo "    fn f_$id() {"
      echo "        aomi_sdk::testing::run_fixture!(\"fixtures/$case_name.json\");"
      echo "    }"
    done
    echo "}"
  } >>"$lib"
done

cat >"$work/Cargo.toml" <<EOF
[workspace]
members = [${members%, }]
resolver = "3"

[workspace.package]
edition = "2024"
license = "MIT"
publish = false

[workspace.dependencies]
aomi-sdk = { path = "$sdk", features = ["testing"] }
schemars = "1.0.4"
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
EOF

echo "scratch workspace: $work" >&2
cd "$work"
args=()
for name in "${names[@]}"; do args+=(-p "$name"); done
cargo test "${args[@]}" native_fixtures "$@"
