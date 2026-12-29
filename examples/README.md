# Examples

The packages and the project the [Build docs](https://docs.aomi.dev/build) embed. Each folder is a
project, as `aomi build init` leaves it: a root `aomi.yaml` and `packages/<name>/`.

| Example | What it shows |
|---|---|
| `evm-lend/` | The package to copy: icon, named contracts, a registry token and an own receipt token, guards on every write (Aave V3 pool on Base), one Rust tool (`position`) and a `portfolio` reader. Three fixtures; the reader is tested in `portfolio/tests`. |
| `solana-stake/` | A package with an Anchor IDL (Marinade) and account checks in `calls`, and one Rust tool (`stage_stake`) that decodes a venue's unsigned transaction with `svm::Transaction` and stages it. Three fixtures. |
| `portfolio/` | Three portfolio readers for Aave V3 lending, ERC-4626 vaults and Uniswap V2 pool shares. Native and component tests replay the same block-pinned calls. |
| `agent-project/` | A project with one text-only package and an agent that `extends: aomi/main`. |

Run one as a builder would:

```sh
aomi build doctor --root examples/evm-lend
aomi build test --root examples/evm-lend    # builds the component, packs, checks, runs the fixtures in the sandbox
cargo test -p evm-lend                      # the same fixtures natively (aomi_sdk::testing::run_fixtures!)
```

The portfolio examples use `cargo test --locked -p portfolio-examples` for native replay.
Run `scripts/examples.sh` to build their components and replay the same cases in the sandbox.
The tests in [portfolio/tests](portfolio/tests) check exact positions, confirmation decisions
and host read counts. Calls are keyed by chain, block, target and calldata. Each Multicall3
batch is answered from its individual calls, so the 2, 20, 50 and 500 vault cases can share
one recording. No RPC credentials are needed.

In this repository the Rust packages are workspace members. Their `Cargo.toml` says
`aomi-sdk = { version = "8", … }`, which resolves here only through the root `[patch.crates-io]`
(pointing it at `sdk/`): aomi-sdk 8 is not on crates.io yet. Copied out of this repository, a
package needs the git revision instead, as in [`sdk/README.md`](../sdk/README.md#a-package):
`aomi-sdk = { git = "https://github.com/aomi-labs/aomi-sdk", rev = "6bbd16f855dca1c257696fed220833951246138d", features = ["evm"] }`
(`["svm"]` for `solana-stake`; add `"testing"` in `[dev-dependencies]`).
`scripts/examples.sh` is what CI runs: doctor on each project, the committed
`generated/descriptor.json` is current, and every fixture case passes in the sandbox with this
checkout's `aomi-build-core`.

Notes:
- `generated/descriptor.json` is committed: `contracts!()` compiles it, and publishing refuses a
  component built from another one. `aomi build gen` rewrites it from `aomi.yaml`;
  `generated/contracts.ts` is not committed.
- A package with contracts and tools must compile their types: `aomi_sdk::package!` does, or `aomi_sdk::contracts!()`.
  `solana-stake` uses `staking::ADDRESS` and enables `svm` to decode transactions.
- `solana-stake/.../idl/staking.json` is Marinade's IDL as curated in the packages repo. The
  fixture transaction was built with `@solana/web3.js` 1.98.4: an unsigned legacy transaction with
  `create_idempotent` and a 1 SOL `deposit` for wallet
  `GmaDrppBC7P5ARKV8g3djiwP89vz1jLK23V2GBjuAEGB`; its PDAs match Marinade's mainnet ones.
- The `evm-lend` fixtures encode `getUserAccountData` with `cast`.
- Fixture format 1 names a stage outcome's expectation `prepared` (the WIT name).
