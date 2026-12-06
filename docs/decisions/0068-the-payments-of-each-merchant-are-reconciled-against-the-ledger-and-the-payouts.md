# 0068. The payments of each merchant are reconciled against the ledger and the payouts

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

The review of 2026-12-06, which read the service from the side of each party, found that nothing compares the `payment` table with the ledger. The reconciliation of money-service compares the wallets with the ledger, and because every entry adds up to 0 its `difference` says nothing about the payables of a merchant, the fee revenue or the payouts. The owner decided the same day that every merchant must be able to check that its sales and its payouts are right, and that nothing may be missing without the system noticing. [#283](https://github.com/chrysaor/jaypay-rs/issues/283) asks for a check of each merchant on a schedule and before the payouts: sales are paid out, fees and not paid out, the payables of the merchant in the ledger are its paid payments without a recorded payout, the open clearing of its payouts is its payouts that are not confirmed, the fees of all payments are the fee revenue, and a `SETTLED` payment has one `PAID` payout. A difference is stored with the merchant, both amounts and the time, raises an alert, is listed for staff and stops the payouts of that merchant only.

The two services write in a fixed order, the ledger first: the debit before the payment is `PAID`, the payout entry before the attempt is stored, the confirmation before the payment is `SETTLED`. A check that reads both while payments move would see the ledger one step ahead.

## Options

The issue names the equations, the store, the alert, the list and the stop of one merchant, so there was no choice between them. It names no way to keep payments that are in flight from looking like a mismatch, and only the range of the in-flight amounts below was built.

For when a mismatch holds the payouts of its merchant there were two options. The first holds them only once the next reconciliation sees the mismatch again, because a payment id is taken before the payment commits, so a payment with a smaller id can commit after the books were read and show as a mismatch for one reconciliation. The second holds them in the reconciliation that first sees the mismatch. The first was built and then dropped: the owner chose on 2026-12-07 to hold at once, because the service handles money, and when in doubt it does not send it out.

For the schedule, the first build ran every `PAYMENT_MERCHANT_RECONCILE_EVERY_SECONDS`, 300 in every environment, read once at start. The owner decided on 2026-12-07 that it runs every hour and that an operator can change it in the admin console.

## Decision

- money-service answers `GET /ledger/merchants`, the payables, open payouts and confirmed payouts of each merchant and the fee revenue, read in one `REPEATABLE READ` transaction, and with `upTo` it counts only the entries of the payments up to that payment id, read from the key of the entry.
- payment-service reads its own books first, in one `REPEATABLE READ` transaction, then the ledger up to the largest payment id it read, so the ledger answers no payment it has not read. Each equation compares quantities that only grow, and accepts a ledger between what the payments expect and that plus the amounts of the payments whose next step the ledger may already hold. A step the ledger took ahead of the payment is in that range, and a missing or extra entry is outside it.
- A mismatch is stored in `merchant_reconciliation_mismatch` and holds the payouts of its merchant from the reconciliation that first sees it, so the settlement run that found it pays that merchant nothing. The next reconciliation that does not see it fills `resolved_at` and releases the payouts in the same run. The fee revenue is one account for all merchants, so its mismatch holds no payout.
- It runs on a schedule and in every settlement run before it pays out. The schedule is one row of `merchant_reconciliation_schedule`, 60 to 86400 seconds, and `PAYMENT_MERCHANT_RECONCILE_EVERY_SECONDS`, 3600 in every environment, stands in for it until the first change. Every 30 seconds each instance reads the stored schedule and reconciles once the last reconciliation of any instance is that old, so every instance follows one value without a restart. An operator changes it with `PUT /settlement/merchant-reconciliation/schedule`, a reason code, a reason and an optional reference, and the change and its row in `merchant_reconciliation_schedule_change`, which a trigger keeps from being changed or deleted, are written in one transaction. A held merchant's payments carry the reason `MERCHANT_NOT_RECONCILED` on the lists of #266 and #281.
- Staff read the open mismatches, a merchant reads whether its payments reconcile under the rule of 0064, and an operator reconciles again with a reason, recorded in `review_action` as the actions of 0058 are. That action changes no money, because a ledger is corrected only by a new entry.

## What we gave up

- A mismatch smaller than the amount of a payment in flight hides until that payment moves on.
- A payment that commits after the books were read with a smaller id than the largest one read shows as a mismatch for one reconciliation. Its merchant is then held for that run, and its payouts leave one settlement run later, about 30 seconds, and the alert `MerchantPaymentsDoNotReconcile` may fire for that time.
- The comparison with the transfers that banking-service sent, the second half of the second point of the issue, is not built. It needs the transfers of banking-service by payout, which [#279](https://github.com/chrysaor/jaypay-rs/issues/279) brings.
- A `SETTLED` payment without an attempt, settled by `POST /payment/finish-settlement` or before 0.8.0, and a payout recorded with an opening entry before 0.15.0, show as mismatches for good, because the data the Java version left are no longer considered, as in 0063.
- A settlement run reconciles before it pays out whatever the schedule, so the hour lets no payout leave unchecked. A settlement run with no payment to pay out and no merchant held does not reconcile, so a mismatch that appears while nothing waits, such as an entry the ledger gains, is found up to an hour later, or as late as the schedule an operator sets, and until then neither the alert nor the list shows it. `MerchantsNotReconciled` waits 15 minutes past the schedule.
- Every instance reads the whole `payment` table and every merchant of the ledger in each settlement run and on its schedule.
- The `SALES` equation holds by the check constraint on each payment, so it finds nothing until the schema changes.
- The mismatches have no screen in the admin console, [#288](https://github.com/chrysaor/jaypay-rs/issues/288).

## When to decide again

- When #279 lets payment-service read the transfers of banking-service, the check compares them with the `PAID` payouts.
- When the scan of every payment costs too much, the check reads from a mark instead of the whole table.

## Links

- [#283](https://github.com/chrysaor/jaypay-rs/issues/283)
- [#279](https://github.com/chrysaor/jaypay-rs/issues/279)
- [#288](https://github.com/chrysaor/jaypay-rs/issues/288)
- [0058](0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md)
- [0063](0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md)
- [0064](0064-a-merchant-reads-its-own-payments-and-payouts-with-its-api-key-or-as-the-signed-in-member.md)
