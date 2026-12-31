# Aomi SDK Agent Guide

This repository holds the guest SDK for Aomi packages and the tools around it. Packages
themselves live in the packages repository.

## Structure

- `sdk`: the `aomi-sdk` crate (`Tool`, `package!`, `http`, `secrets`, `chain`, `simulation`,
  `svm`, `fixture`, `testing`, `trace`; features `evm`, `svm`, `trace`, `fixture`, `testing`).
- `openapi`: the `aomi-openapi` crate and binary.
- `spec`, `sandbox`, `idl`, `build-core`: `aomi-spec`, `aomi-sandbox`, `aomi-idl` and the
  `aomi-build-core` binary behind `aomi build` (`test` runs fixture cases in the sandbox, `record` writes one from a live call).
- `sdk/wit`: the `aomi:package@1.0.0` contract. It is byte-identical to the host's copy and a
  test pins its digest; change it only together with the host.
- `macros`: `aomi-sdk-macros`, the contract types `package!` generates (`contracts!()` stays for tests).
- `progenitor-impl`, `progenitor-client`: the OpenAPI client generator behind
  `aomi-openapi gen-client` and the runtime its clients use; `progenitor-client/fixture`
  proves generated clients compile.
- `sdk/examples`: two example packages.
- `examples`: the docs examples (projects with a root aomi.yaml); their Rust packages are workspace members, `aomi-sdk = "8"` patched to `sdk/`. That requirement resolves only inside this repo (8 is not on crates.io): docs for builders outside it give the git pin from `sdk/README.md`, and `aomi build tool add` / `aomi-openapi` write the git revision they were built from (`build.rs`; switch `SDK_ON_CRATES_IO`). Change them together with the docs pages that show them.
- `docs/`: package layout, the `aomi-openapi` guide and `aomi-yaml-reference.mdx`, which `spec/tests/reference.rs` writes from the schema (the docs repository copies it).

## Rules

- The guest API, the WIT and every public name are used by the packages repository and
  the host: keep them stable unless the change is the point of the work.
- Packages build for `wasm32-wasip2`; tool logic is tested natively with `aomi_sdk::testing`.
- Public docs and rustdoc are read by outside builders: say what the code does, not how it
  got there.
- Keep tool descriptions and generated text true to behaviour; models read them.

## Validation

Run what CI runs (`.github/workflows/ci.yml`):

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets --all-features -- -Dwarnings`
- `cargo clippy -p aomi-sdk -p hello-reader -p keyed-header --target wasm32-wasip2 -- -Dwarnings`
- `cargo test --workspace --all-features`
- `cargo publish --dry-run -p aomi-sdk-macros -p aomi-progenitor-impl -p aomi-sdk -p aomi-progenitor-client`

## Releases

`aomi-sdk-macros`, `aomi-progenitor-impl`, `aomi-sdk` and `aomi-progenitor-client` are
published to crates.io together by the manual `Publish SDK` workflow. Bump their versions
and `CHANGELOG.md` in the same change.

## Pull requests

- Branch from `main` and open PRs against `main`.
- Keep unrelated local files out of commits.
- After opening a PR, wait for CI and report its actual result.
