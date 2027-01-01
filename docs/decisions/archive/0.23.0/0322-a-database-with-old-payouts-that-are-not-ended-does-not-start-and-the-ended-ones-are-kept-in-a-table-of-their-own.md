# 0322. A database with old payouts that are not ended does not start, and the ended ones are kept in a table of their own

## Release

0.23.0

## Status

accepted

## Context

0.23.0 ends with the code of one transfer for each payment removed, [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073), and does not go back to 0.22.0, decision [0320](0320-an-environment-on-0-23-0-does-not-go-back-to-the-old-payouts.md). The handover of a payout to the batches is not part of the release either. So nothing in 0.23.0 can end a payout the sender of 0.22.0 left open.

The reconciliation of each merchant, the check of the payments against the ledger, the refunds, the lists and the sales report still read `payout` and `payout_payment`, decision [0314](0314-a-payment-of-the-batches-is-marked-on-its-row-of-payout-preparation.md). The schema of a release has to work for the release before it during the rollout, so the two tables cannot be dropped or changed in 0.23.0.

## Options

1. Keep reading the old tables and drop nothing. The records stay under the names and the open states of a sender that no longer exists, and nothing says whether a row is ended.
2. Refuse to start while anything of the old sender is not ended, copy the ended rows into a narrow table that admits only ended states, and read that table. Drop the old tables a release later.
3. The same, with a trigger or a constraint on `payout` that refuses a write after the copy.

## Decision

Option 2.

- **The start refuses before it changes anything.** payment-service reads what the old sender left in one read-only transaction after the schema of 0.22.0 is reached and before its own migrations, and again after them and at every later start. It ends with `OLD_PAYOUTS_NOT_ENDED`, the number of each kind, what ends each kind and the address of the runbook.
- **Not ended** is: a payout that is `UNCONFIRMED`, `PROCESSING` or `NEEDS_REVIEW`; one closed as not paid before the bank answered and not answered since; a `CLOSED_BUT_PAID` or `PAID_DESPITE_REFUSAL` no person acknowledged; a second payment of the bank whose claim is not booked; a `PAID` payment the old sender quoted, started, prepared or tried, unless the batches hold it; a handover that was asked and not taken; a payout that is not of one payment or has no public id; and a row of `payout` that changed after the copy.
- **`old_payout` holds one row for each `payout`** with every value of it, its `payout_id`, public id and request id, and the payment and the attempt of its one row of `payout_payment`. Its checks admit the seven ended states only, a close without the bank only with the answer, and the two states a person has to see only acknowledged. The copy filters nothing: a row that does not fit fails the migration and is not left out.
- **The copy and the moved reads are merged together with the removal of the code that writes `payout`.** A copy runs once in a database. While `main` still holds the old sender, a row written after the copy would be read by nothing.
- **The old tables stay in 0.23.0** and are dropped by 0.24.0, with the reads of before that the tests keep for the comparison.
- **No trigger and no constraint on `payout`.** The logic stays in the service, and a constraint that refuses the writes of 0.22.0 would break the rule for the schema during the rollout.

## What we gave up

- The schema does not keep an instance of 0.22.0 from writing a payout during the rollout. The upgrade is done under a stop of every payout, and a row that was written anyway is found by the next start and not while the instances run.
- A database that could be finished only by the handover needs a build that still holds it.
- A payout with no payment or with several is refused and not kept. No release wrote one.
- Two releases carry two copies of the same records.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The runbook](../../../runbooks/old-payouts-before-0-23-0.md), [the states](../../../flow-states.md#the-payouts-the-old-sender-left), [the limits](../../../limitations.md)
