# 0329. money-service reads no table of the payouts of one payment and refuses a database where one still decides

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

0.25.0 drops the six tables of the payouts of one payment that 0.23.0 reads, see [0327](0327-the-old-tables-go-in-two-releases-and-each-drop-refuses-a-database-with-open-work.md): `payout_reservation`, `payout_movement`, `payout_return`, `payout_cancellation`, `payout_evidence_hold` and `payout_budget_limit`. 0.24.0 has to run on the schema 0.25.0 leaves, so its code may not read them. money-service 0.23.0 reads them in three places and writes one column:

- The cash comparison names the request of a `confirmed:payout:<payment>` by the `attempt_key` of its reservation, and closes the pair only with the line the receipt in `payout_movement` names and without a hold, return or cancellation, decision [0230](archive/0.22.0/0230-a-reserved-payout-is-matched-only-with-the-line-its-receipt-names.md). It also refuses every other entry under the request of a reserved payout.
- The round of the payouts is one above the higher of the round in `payout_budget_limit` and the one in `payout_usage`, and a publication writes both.
- The function that changes a limit of the batches refuses a limit above zero while an old limit is above zero or an old payout is unresolved.

No release writes a row of the five tables of the payouts, and since migration `0115` nothing raises an old limit. The receipt of a payout, its attempt, its hold, its return and its cancellation are in no other table: the ledger holds the amount and the payment of a confirmation and nothing of the transfer.

## Options

- Copy what the cash comparison needs into a table that stays. 0327 decided that the rows are kept nowhere else, and the copy would keep the rule of 0230 alive for payouts no release sends.
- Read the tables while they exist and go without them after the drop. The answer of the comparison would then change with the schema, on the day of 0.25.0 and not on the day of a decision.
- Read none of them, and let the migration take only a database in which they decide nothing any more.

## Decision

The third.

Migration `0116` takes the lock of the payout limits, locks the five tables against a write and looks once. It ends with `OLD_PAYOUT_NOT_RESOLVED` while a reserved payout is held or has neither a movement nor a cancellation, which is what the function of the limits asked. It ends with `OLD_PAYOUT_NOT_COMPARED_WITH_THE_BANK` while the line of the bank of a reserved payout that the comparison walks has no item, while that item is open although the payout moved and neither came back nor was cancelled, or while an open item of another entry carries its `attempt_key`. A database whose comparison has no start counts as one that walks every entry. Then it replaces the function of the limits by one without the question about the old tables, with the same settings and grants.

In a database the migration took, 0.24.0 answers what 0.23.0 answers:

| What 0.23.0 left | 0.23.0 | 0.24.0 |
| --- | --- | --- |
| A matched payout | Closed, never judged again. A line listed again is reviewed against `cash_allocation_bank` | The same rows, read the same way |
| An entry walked and not matched, of a payout that was returned or cancelled | Never matched, `ALLOCATION_CONFLICT` with a line of its request | Never matched: the entry of a payout of one payment is matched with nothing |
| An entry of a payout without a reservation | `PAYOUT_WITHOUT_RESERVATION` | The same |
| An entry of before the start of the comparison | Not walked | Not walked |

The round is `payout_usage.round_id + 1`, for a usage of the current incarnation with a total limit, and a publication writes `payout_usage` only. Both functions that changed a limit required the round of their table to be the highest published round of the incarnation, and every publication of 0.23.0 wrote both tables the same number, so where both exist they are equal and the next round is the one 0.23.0 computes. While both releases run, a round of 0.24.0 leaves `payout_budget_limit` one behind, and 0.23.0 takes the higher of the two and writes both, so the number goes up by one with each publication and no run publishes a number twice. Without a row in `payout_usage` 0.24.0 decides no round. 0.23.0 did when only old limits existed, which paid nothing. The first approval of a limit of the batches makes the row with the highest published round.

## What we gave up

A database with a payout of one payment that 0.23.0 cannot match, such as one whose line the bank lists under another number, stays on 0.23.0 until the owner decides. The same holds for a database that had such payouts and never began its cash comparison.

0.23.0 refused an entry that is posted under the `attempt_key` of an old payout. 0.24.0 refuses only the ones that exist at the migration. `POST /ledger/bank-claims/paid-twice` can post a later one and nothing calls it. It goes with the rest of the old code in 0.24.0.

The approval of a limit of the batches no longer looks at the old payouts itself. It relies on migrations `0115` and `0116` and on nothing writing the tables.

## When to decide again

When a database is refused by `0116` and 0.23.0 cannot bring it to a state the migration takes.

## Links

- [#963](https://github.com/chrysaor/jaypay-rs/issues/963)
- `tests/old_tables_dropped_in_0_24_0.rs`, `tests/cash_pass/payouts.rs`, `tests/cash_pass/batches.rs` and `tests/payout_batches/grants.rs` of money-service
