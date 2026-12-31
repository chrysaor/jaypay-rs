# 0311. A payout account is designated only after the old sender is closed

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The sender of one payout for each payment reads the funding account of a merchant and sends at once. A payout account, [0296](0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md), is paid to only by the batches, and only two banking days after it was designated. While both exist, a merchant with a payout account could still be paid to its funding account without the wait. The fourth design of the change of the payout account, approved by the owner on 2026-12-30, therefore opens the designation and the change only once the old sender is stopped, and the third plan of the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) puts the closure of [0299](0299-the-old-payout-sender-is-closed-where-the-bank-is-written.md) before the designations. Until now only the order of the runbook kept this.

Two more things showed in the first designation. Its actor was `payment-service` also when the merchant named the account itself. And a merchant that named an account while it already had another got 200 with a masked account number, so it could not see that its account was not kept.

## Options

1. Keep the order in the runbook only.
2. A switch in the configuration of banking-service that opens the designation.
3. Read the row of the closure in the transaction that writes a designation.

## Decision

Option 3.

- The transaction that writes a revision of `payout_designation` reads `old_payout_sender_closure` after it took the lock of the merchant and decided that it would write, and writes nothing without the row. This holds for the sources `ADMISSION`, `SEED` and `MERCHANT` and for a change. The answer is 409 `OLD_PAYOUT_SENDER_NOT_CLOSED`.
- The read takes no lock against the closure. The row is never removed, so a row that was read stays. A closure that is not committed yet reads as an open sender, the request is refused and is sent again. The closure itself waits for every booking of the old sender under way, so a committed row means that no payout of the old sender starts after it.
- The same row is read once before the bank is asked, so that an open sender costs no call to the bank. That read decides nothing: the one in the transaction does.
- A request that writes nothing is answered as before: the account of now, and a first designation for a merchant that has one. The preview and the read are not held back, because the preview is used before the closure.
- payment-service reads the 409 as an answer that settles nothing and asks again on the next run. Its code did not change, and a test holds it.
- A first designation with the source `MERCHANT` keeps the member number of the merchant as its actor, as a change does. The other sources keep `payment-service`.
- A first designation with the source `MERCHANT` that names another account than the one the merchant has is answered 409 `PAYOUT_ACCOUNT_CHANGED` with the account of now. The same account is answered 200. `ADMISSION` and `SEED` are answered with the designation that is there, as before. The first look and the decision under the lock of the merchant use one function.

Option 1 leaves the order to a person at every cutover and every restore. Option 2 is a second truth beside the row and can be on in one instance and off in another.

## What we gave up

- A test and a local stack have to close the old sender before they designate.
- banking-service cannot designate ahead of the closure to shorten the cutover. The wait of two banking days of every merchant starts after the closure.
- The check reads a table of the old sender from the code of the payout account. It is removed together with the old sender and `old_payout_sender_closure`, in the last part of the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073).

## When to decide again

When the old sender and its tables are removed: the check goes with them. Or when a payout account has to be designated while the old sender still pays.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The first designation](../api-contract.md#post-bankingpayout-accountsmerchantiddesignation), [the change](../api-contract.md#put-bankingpayout-accountsmerchantid), [the states](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/flow-states.md#the-closure-of-the-old-payout-sender), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#the-closure-of-the-old-sender-at-the-bank)
