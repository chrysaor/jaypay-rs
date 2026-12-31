# 0300. The single grant of the ledger is closed under the lock of the budget

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

money-service grants a payout in two ways: `POST /ledger/payouts/dispatch-grants` reserves the payout of one payment, and the grant of a batch reserves a batch. The cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) leaves the entries of the ledger at one payout for each payment and puts those payments into batches. From then on a grant for one payment and a batch could cover the same payment.

Today the single grant is refused by its settings: it needs two rows of `payout_budget_limit`, and it is refused while `payout_total_limit` has a row. banking-service of this release does not call it, 0.22.0 does when `BANKING_PREPARE_PAYOUTS` is on. Both routes share the switch `MONEY_PAYOUT_DISPATCH_GRANTS`, which the cutover turns on. A setting can be changed back, and the third plan of the cutover, approved on 2026-12-31, asks for a closure that cannot. [0299](0299-the-old-payout-sender-is-closed-where-the-bank-is-written.md) is the same closure at the bank.

## Options

1. Rely on the settings.
2. Remove the route and the reservation of one payment now.
3. A row that is written once, read where the reservation is committed.

## Decision

Option 3.

- `single_payout_grant_closure` has at most one row, with the staff member, the reason and the reference of the evidence. It is never removed.
- Every grant of one payment already takes the advisory lock of the payout budget alone, under `READ COMMITTED`. The grant reads the row in the statement after the lock and the closure takes the same lock. The closure waits for a grant under way and keeps its reservation, and a later grant sees the row.
- After the closure no reservation is committed. A request without one is refused and counted on the row with its attempt key.
- A repeat for a reservation of before answers `INQUIRE_ONLY`, also while it is open. Before the closure an open reservation is granted again so that a lost answer can be sent under the same key, [0272](0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md). After it the sender of one payment must not send at all, and the inquiry tells what the bank did.
- The routes that take evidence for a reservation of before stay as they are.
- money-service may insert the row and count on it, by column privileges, and may not change or delete the rest.

Option 2 is the end state and belongs to the last part of the cutover, which the owner approves apart: the tests of recovery make their reservations through this route. Option 1 leaves the closure to an environment variable and two tables of limits.

Nothing calls the closure yet. Its command comes with the cutover runner.

## What we gave up

- A reservation that was open at the closure is never granted again. If its sender had not sent, the payment waits until the inquiry proves that and the cutover takes it over.
- A release from before money migration `0111` grants without reading the row. Its instances stay stopped.
- The closure cannot be undone by a person.

## When to decide again

When the route and the reservation of one payment are removed.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The states](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/flow-states.md#the-closure-of-the-single-grant), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#the-closure-of-the-single-grant-at-the-ledger), [the route](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#post-ledgerpayoutsdispatch-grants)
