# Lend on Base

Use Aave V3 on Base to supply a token, withdraw it, or show a position. Amounts use the token's own decimals.

## Supply

1. Check the wallet's balance of the token and its allowance to `pool`.
2. If the allowance is short, stage an approval to `pool` for the amount.
3. Stage `supply` on `pool` with the token as `asset`, the amount, the wallet as `onBehalfOf` and referral code 0.
4. Simulate the approval and the supply together, in that order, before asking the person to sign.

## Withdraw

1. Call the `position` tool first. With debt open, withdraw only what keeps the health factor above 1.
2. Stage `withdraw` on `pool` with the token as `asset`, the amount (or the largest uint256 for everything) and the wallet as `to`.
3. Simulate it before asking the person to sign.

## Show a position

Call the `position` tool. It returns collateral, debt and borrowing room in US dollars, and the health factor. A health factor of `none` means there is no debt.
