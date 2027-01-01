# 0333. The proof of old obligations and the refund without a wallet are removed, and each migration refuses a database that still needs them

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

0.23.0 kept four pieces of code for states that only 0.22.0 made, and 0.24.0 is deployed on 0.23.0 only, see [0327](0327-the-old-tables-go-in-two-releases-and-each-drop-refuses-a-database-with-open-work.md).

- money-service proved the payouts that were recorded before `payout_obligation` existed: the worker `prove-payout-obligations` once for each, and the record of a refund of such a payment at that moment. What it could not prove it kept in `payout_obligation_unproven`, counted in `jaypay_payout_obligations_unproven` and reported with `PayoutObligationUnproven`. Since [0325](archive/0.23.0/0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md) every payout is recorded with its obligation in one transaction, so no new payout needs a proof.
- `POST /ledger/bank-claims/paid-twice` booked the second transfer of a payout of one payment. Only payment-service of 0.22.0 called it, see [0329](0329-money-service-reads-no-table-of-the-payouts-of-one-payment-and-refuses-a-database-where-one-still-decides.md).
- payment-service kept a refund as `NO_WALLET_TO_RECEIVE` when money-service answered that the payer is not valid, let staff close it after the ledger made it void, and reported it with `RefundHasNoWalletToReceiveIt`. No money-service since 0.23.0 gives that answer, see [0277](archive/0.23.0/0277-the-ledger-takes-money-that-comes-back-whatever-the-state-of-the-member.md).
- wallet-service read the failure `NoBankAccount` of a top-up 0.22.0 stored as `BankAccountNotConfirmed`, see [0275](archive/0.23.0/0275-a-top-up-without-a-registered-account-is-refused-before-it-starts.md), and ended a pass over the top-ups that 0.22.0 had moved, by comparing `moved_at` with `own_moved_at`.

0.23.0 still runs on the schema 0.24.0 leaves. In the tag `v0.23.0`, payment-service writes and reads `NO_WALLET_TO_RECEIVE` (`src/adapter/persistence.rs`, `src/adapter/money.rs`), money-service reads and writes `payout_obligation_unproven`, and wallet-service reads `own_moved_at` and `ledger_walked_whole` (`src/adapter/ledger_pass.rs`, `src/adapter/ledger_findings.rs`) and reads both words of the failure.

## Options

- Keep the code until 0.25.0 drops the tables. It would stay reachable and tested for states that 0.24.0 cannot produce, and its alerts would stay in the list.
- Remove the code and turn what is left into another state in the migration, such as a refund that waits into a refused one. That ends work of a person silently.
- Remove the code, and let each migration look once and refuse a database that still holds the state, as `0085` and `0116` do.

## Decision

The third. Nothing of the schema is dropped or narrowed.

| Database | Migration | Refuses with | While |
| --- | --- | --- | --- |
| `money` | `0117` | `OLD_PAYOUT_WITHOUT_AN_OBLIGATION` | An entry `payout:<payment>` has no row of `payout_obligation`, or has a row of `payout_obligation_unproven` |
| `payment` | `0086` | `REFUND_WAITS_FOR_A_WALLET` | A refund is `NO_WALLET_TO_RECEIVE` |
| `wallet` | `0021` | `TOP_UP_LEDGER_PASS_MOVED_BY_0_22_0` | An open pass has a `moved_at` that is not `coalesce(own_moved_at, started_at)` |

Each changes nothing when it refuses and names the page of 0.23.0 that ends the state. The numbers are the next free ones of this branch and change when another migration is merged first.

money-service has no worker, no route, no gauge and no alert for the proof. A refund of a payment whose payout has no obligation is not recorded and not proved: it answers 500 and is kept in `refund_line_unproven` with the new reason `PAYOUT_WITHOUT_AN_OBLIGATION`, which `0117` adds to the check of that column. The other reasons stay in the check, because 0.23.0 writes them. `payout_obligation_unproven` stays, empty of rows that matter, and nothing of 0.24.0 reads or writes it. An obligation that 0.23.0 proved keeps `VERIFIED_LEGACY` and is read like any other. A claim that the route booked is read, answered and recovered as before.

payment-service has no status `NO_WALLET_TO_RECEIVE`, no close of a refund and no alert for it. An answer `NO_WALLET_TO_RECEIVE` of the ledger is one it does not read, so the refund stays `REQUESTED` and is asked again. The column has no check to narrow, and the index `refund_open` keeps the word. `POST /ledger/refunds/void` of money-service stays for a payment-service of 0.23.0, and a refund it made void ends `REFUSED` with `CLOSED_BY_STAFF` when 0.24.0 asks the ledger about it. The gateway routes no close.

wallet-service reads one word for the failure. Migration `0021` writes `NoBankAccount` as `BankAccountNotConfirmed` in the state of the stored top-ups and in the failure of the ledger steps that wait in the outbox, which 0.23.0 reads as well, since it reads both words and writes only the new one. It still sets `own_moved_at` at each step and writes `ledger_walked_whole`, because 0.23.0 reads them, and no longer reads `own_moved_at` to run a pass.

`payout_preparation.account_id` needed no change: neither 0.23.0 nor 0.24.0 writes it.

### What catches what the two alerts caught

- `PayoutObligationUnproven` fired for a payout of before the obligations that the ledger could not prove. No such payout can enter: `0117` refuses the database, and every payout 0.24.0 records has its obligation in the same transaction. Should an entry `payout:<payment>` stand without an obligation all the same, a refund of that payment is kept in `refund_line_unproven` and `RefundLineUnproven` fires, and a batch that names the payment is answered `PAYOUT_RECORDED_OTHERWISE`, so it is not paid again. Without a refund and without a batch nothing reports it, which is the same as before a worker looked.
- `RefundHasNoWalletToReceiveIt` fired for a refund in a status nothing sets any more. A refund the ledger does not record stays `REQUESTED`, and `RefundNotRecorded` fires after 15 minutes and `RefundStaysOpen` after a day.

## What we gave up

A database with a payout that 0.23.0 kept apart stays on 0.23.0 until the owner decides, because 0.23.0 has no step of a person that ends such a row. The same holds for a payout its worker cannot read.

A refund of a payout without an obligation is no longer proved at the moment of the refund. The proof was the one way 0.23.0 ended a row it kept apart.

Staff can no longer close a refund without moving money. No route of 0.24.0 ends a `REQUESTED` refund without the ledger, as the [runbook](../runbooks/refund-controls.md) says.

The test of a top-up 0.22.0 started without an account, which 0275 said to delete, stays with the word the migration wrote, because it is the one test that voids such a top-up to its end.

## When to decide again

When a database is refused by one of the three migrations and 0.23.0 cannot bring it to a state the migration takes, and when 0.25.0 drops `payout_obligation_unproven` and the old reasons.

## Links

- [#963](https://github.com/chrysaor/jaypay-rs/issues/963)
- `tests/payout_proof_removed_in_0_24_0.rs` and `tests/refund_line.rs` of money-service, `tests/upgrade_from_0_23_0.rs` and `tests/refunds.rs` of payment-service, `tests/upgrade_from_0_23_0.rs` of wallet-service
- [The runbook of a refund the ledger cannot place](../runbooks/refund-line-unproven.md)
