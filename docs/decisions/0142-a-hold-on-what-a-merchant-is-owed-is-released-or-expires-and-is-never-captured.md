# 0142. A hold on what a merchant is owed is released or expires and is never captured

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

Decision [0140](0140-a-hold-sets-money-of-a-wallet-aside-and-names-where-its-capture-goes.md) holds the wallet of a member and what a merchant is owed, and its first steps held only the wallet. [#358](https://github.com/chrysaor/jaypay-rs/issues/358) left the account of the merchant.

Two things were open. The balance row of a merchant only added what an entry changed, so nothing kept a payout or a refund from taking what a hold set aside. And the comparison of the ledger of each merchant counts the entries of a payout and of a refund by their keys, so an entry under the key of a hold that debits what a merchant is owed would be money the comparison cannot name.

## Options

1. A hold on what a merchant is owed is captured like a hold on a wallet, by one entry under the key of the hold.
2. It is only released or expires. A flow that takes the money records its own payout or refund after the release.
3. Leave the account of the merchant out of 0.19.0.

For the debits of a merchant with an open hold:

1. Refuse every debit that takes what the merchant is owed below zero, with or without a hold.
2. Refuse only a debit that leaves the merchant owed less than its open holds set aside.

## Decision

Option 2 of both.

- `POST /ledger/holds` takes `MERCHANT_PAYABLES` with the merchant as the owner and no counter lines. It raises `reserved` of the balance row when the row is owed at least the amount above what it reserves.
- A capture of such a hold answers 409 `HOLD_NOT_CAPTURABLE` and the hold stays open.
- A payout, a refund before the payout, a whole refund through `/money/refund` and an adjustment of a staff member that would leave the merchant owed less than its open holds set aside answer 409 `MERCHANT_MONEY_HELD`. It is not kept as a final refusal, because the same request is recorded once the hold ended. A merchant without an open hold is debited as before.
- The statement that changes the balance row for an entry refuses the same, so an entry that no command checked fails and is not recorded.
- payment-service reads `MERCHANT_MONEY_HELD` as no answer and not as a refusal: the refund stays requested and the payout stays untried, and the next round sends each again.
- A hold is in KRW. The statements of a hold change only the row of that currency, and a recount of a row of another currency counts no hold.
- The reconciliation reports a row that reserves another amount than its open holds, and the recount of a balance row sets what it reserves from its open holds and keeps both amounts.

## What we gave up

- A flow cannot take held money of a merchant in one step. It releases the hold and records its payout or refund, and another debit can take the money between the two.
- An entry that takes held money without a command that checks it fails as a fault of the store, with a line of the log.
- No flow opens such a hold yet. remittance-service and banking-service do not debit what a merchant is owed, so only payment-service reads the code.
- A refund or a payout that waits for a hold has no state of its own in payment-service. It shows as a refund in progress and as a payout not tried until the hold ended.
- A merchant that is owed less than zero and has no open hold is debited as before.
