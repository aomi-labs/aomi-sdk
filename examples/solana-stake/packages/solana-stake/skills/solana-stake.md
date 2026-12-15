# Stake SOL

Stake SOL for mSOL with Marinade on Solana mainnet, or swap mSOL back to SOL at once. Both use nine decimals. Stage instructions on `staking` with `svm_stage_ix`. Its IDL resolves the fixed accounts and program-derived addresses: pass the remaining accounts by name in `encode.account_pubkeys`.

## Stake

1. Check the wallet's SOL. Leave enough for fees and the rent of a new token account.
2. Derive the wallet's associated token account for the mSOL mint in the IDL. Read it with `svm_get_account_info`. If it does not exist, stage the Associated Token Program's `create_idempotent` first.
3. Stage `deposit` with the amount in lamports, the wallet as `transfer_from` and that token account as `mint_to`.
4. Simulate both instructions together and show the mSOL the wallet receives.

When a venue hands you a ready unsigned staking transaction instead, pass it to the `stage_stake` tool. It checks the transaction and stages it.

## Unstake now

1. Find the wallet's mSOL with `portfolio_read`. Set `view` to `holdings`, `chain` to `solana`, and `mint` to the mSOL mint in the IDL.
2. Stage `liquid_unstake` from that token account, with the wallet as `get_msol_from_authority` and `transfer_sol_to`.
3. Simulate it and show the SOL the wallet receives. The instant exit pays a fee that depends on pool liquidity.
