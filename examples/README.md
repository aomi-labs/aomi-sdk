# Examples

The packages and the project the [Build docs](https://docs.aomi.dev/build) embed. Each folder is a
project, as `aomi build init` leaves it: a root `aomi.toml` and `packages/<name>/`.

| Example | What it shows |
|---|---|
| `evm-lend/` | A package with `[onchain]` money checks on Base (Aave V3 pool), titles with amounts for its writes and a read, and one Rust tool (`position`, titled, its wallet field typed with `#[aomi(wallet)]`) that reads through `onchain!()` and `chain::evm`. Three fixtures. |
| `solana-stake/` | A package with an Anchor IDL (Marinade), `[onchain]` account checks, titles with amounts in SOL and mSOL, a plain account (`state`) and a registry token (`msol`), and one Rust tool (`stage_stake`) that decodes a venue's unsigned transaction with `svm::Transaction` and stages it. Three fixtures. |
| `agent-project/` | A project with one text-only package and an agent that `extends = "aomi/main"`. |

Run one as a builder would:

```sh
aomi build doctor --root examples/evm-lend
aomi build test --root examples/evm-lend    # builds the component, packs, checks, runs the fixtures in the sandbox
cargo test -p evm-lend                      # the same fixtures natively (aomi_sdk::testing::run_fixtures!)
```

In this repository the two Rust packages are workspace members. Their `Cargo.toml` says
`aomi-sdk = { version = "8", … }`, which resolves here only through the root `[patch.crates-io]`
(pointing it at `sdk/`): aomi-sdk 8 is not on crates.io yet. Copied out of this repository, a
package needs the git revision instead, as in [`sdk/README.md`](../sdk/README.md#a-package):
`aomi-sdk = { git = "https://github.com/aomi-labs/aomi-sdk", rev = "6bbd16f855dca1c257696fed220833951246138d", features = ["evm"] }`
(`["svm"]` for `solana-stake`; add `"testing"` in `[dev-dependencies]`).
`scripts/examples.sh` is what CI runs: doctor on each project, the committed
`generated/descriptor.json` is current, and every fixture case passes in the sandbox with this
checkout's `aomi-build-core`.

Notes:
- `generated/descriptor.json` is committed: `onchain!()` compiles it, and publishing refuses a
  component built from another one. `aomi build gen` rewrites it from `aomi.toml`;
  `generated/onchain.ts` is not committed.
- A package with `[onchain]` entries and tools must compile `aomi_sdk::onchain!()`.
  `solana-stake` uses `staking::ADDRESS` and enables `svm` to decode transactions.
- `solana-stake/.../idl/staking.json` is Marinade's IDL as curated in the packages repo. The
  fixture transaction was built with `@solana/web3.js` 1.98.4: an unsigned legacy transaction with
  `create_idempotent` and a 1 SOL `deposit` for wallet
  `GmaDrppBC7P5ARKV8g3djiwP89vz1jLK23V2GBjuAEGB`; its PDAs match Marinade's mainnet ones.
- The `evm-lend` fixtures encode `getUserAccountData` with `cast`.
- Fixture format 1 names a stage outcome's expectation `prepared` (the WIT name).
