# 0325. A merchant is paid by batch and in no other way

## Release

0.23.0

## Status

accepted

## Context

payment-service lost its sender of one payout for each payment in [0323](0323-the-sender-of-one-payout-for-each-payment-is-deleted.md), and the value files set every switch of the batches to `true` in [0324](0324-the-value-files-switch-the-payouts-by-batch-on.md). banking-service, money-service and remittance-service still held the other way: seven switches with one value left, the grant of a payout of one payment with its reservation, receipt, cancellation and hold, the closures of the old sender and of the single grant, and the handover of a payout to the batches. An environment on 0.23.0 does not go back, [0320](0320-an-environment-on-0-23-0-does-not-go-back-to-the-old-payouts.md), and payment-service of 0.23.0 does not start on old payouts that are not ended, [0322](0322-a-database-with-old-payouts-that-are-not-ended-does-not-start-and-the-ended-ones-are-kept-in-a-table-of-their-own.md). No code of 0.23.0 calls any of it.

A switch that every file sets is still a way to turn the batches half off, and `BANKING_PREPARE_PAYOUTS` was also what limited `POST /banking/firmbanking/request` to remittance-service: with it off, any service with a token moved money out of the firm account.

## Options

- Keep the code and the switches until 0.24.0 and delete them with the tables. The other way to pay stays reachable for one more release by one value.
- Delete the switches and keep the routes answering 410. The services would carry routes that nobody of this release calls, for callers of 0.22.0 that are refused either way.
- Delete the switches, the routes and the code now, keep the tables and every reader of a row of before, and name what 0.24.0 deletes.

## Decision

The third.

- **Switches.** `BANKING_PAYOUT_ACCOUNTS`, `BANKING_PREPARE_PAYOUTS`, `BANKING_SIMULATE_PAYOUTS`, `BANKING_DELIVER_PAYOUT_EVIDENCE`, `MONEY_PAYOUT_DISPATCH_GRANTS`, `PAYOUT_DECIDING_ROUNDS` and `REMITTANCE_TRANSFER_PROOFS` are read no more, and what each turned on is what the service does. `LEDGER_HOLDS_OPEN` stays. `scripts/verify/payouts_by_batch.py` replaces the check of the switches: the four services are deployed together, each proves its name, and banking-service knows where remittance-service is.
- **The bank.** A transfer to a bank is taken from remittance-service with a proven name and from nobody else, whatever the configuration says. `callers.json` names it alone for the route, and `tests/transfer_boundary/remittance_caller.rs` holds that payment-service is refused.
- **Routes.** Fifteen are gone. banking-service: `GET` and `POST /banking/old-payout-sender/closure` and `GET /banking/old-payout-sender/transfers`. money-service: `POST /ledger/payouts`, `/ledger/payouts/confirm`, `/cancellations`, `/dispatch-grants`, `/evidence-holds`, `/movements`, `/outcome` and `/returns`, `GET` and `POST /ledger/payouts/single-grant-closure`, `POST /ledger/payout-batches/handovers` and `GET /ledger/payout-batches/recorded/{paymentId}`. The error codes `OLD_PAYOUT_SENDER_CLOSED`, `OLD_TRANSFERS_NOT_FOR_A_MEMBER`, `INVALID_OLD_TRANSFERS_ASKED`, `PAYOUT_NOT_RECORDED` and `PAYOUT_EVIDENCE_REQUIRED` went with them.
- **What stays.** Every reader of a row of before: the statement of the bank still classifies a line `settlement-`, the cash position and its pass still read the movements, returns, cancellations and holds of a payout of one payment, and a payout that 0.22.0 recorded is answered `PAYOUT_RECORDED_OTHERWISE` and never goes into a batch. The worker `prove-payout-obligations` and `payout_obligation_unproven` stay, because a database of 0.22.0 can hold obligations that are not proved and the gate of the batches reads the proof. `POST /ledger/bank-claims/paid-twice` stays: only payment-service of 0.22.0 calls it, while it ends its old payouts beside a newer ledger, and what it records is a claim that the cash position counts.
- **Mixed releases.** payment-service of 0.22.0 beside these services pays nobody. The ledger answers 404 to the record of a payout, which 0.22.0 reads as not answered: it writes no attempt and asks again at its next run. A confirmation is not taken either, so a payout that was sent and not confirmed stays open. The old payouts are therefore ended while every service is 0.22.0, [the runbook](../../../runbooks/old-payouts-before-0-23-0.md), and the services are rolled out under the stop of every payout in the order remittance-service, money-service, banking-service, payment-service, [the order](../../../runbooks/payouts-by-batch.md#the-order-of-the-rollout). No table and no column was dropped and there is no new migration, so 0.22.0 runs on the schema this release leaves.
- **Tables 0.24.0 can drop.** money-service, read by nobody: `single_payout_grant_closure` and `payout_handover`. money-service, read by the cash position only and written by no release since 0.22.0: `payout_reservation`, `payout_movement`, `payout_return`, `payout_cancellation` and `payout_evidence_hold`, once their rows are moved to where the cash position reads them or proved empty. `payout_budget_limit` only after the number of the round has another home, because the publication of a round reads and advances it there. banking-service, read by nobody: `old_payout_sender_closure`, `payout_cancellation_delivery`, `payout_evidence_case` and `payout_movement_delivery`.
- **Tests.** The tests of the grant of one payout, of the two closures and of the handover are deleted with what they tested. What they held for money is held for a batch: one grant for two instances and one charge, `tests/payout_batches/grants.rs` and `banking_sends.rs`; a stop and a run that decides the round refuse a first and an open grant; the limits of a round and of what is unresolved across merchants; a record once, with its offsets, `recording.rs` and `payment_pays.rs`; the receipt, return, cancel and hold of a batch, `closes.rs` and `releases.rs`. A test that prepared a payout by the old routes records it by the route of the batches, and where it needs what 0.22.0 left, `tests/support/as_0_22_0.rs` writes those rows.

## What we gave up

- A database that still holds an open reservation of a payout of one payment has no code that closes it: its amount stays in `payout_usage.unresolved_amount`. Only the start check of payment-service stands between such a database and this release.
- The mark of the simulated bank is gone from the configuration. banking-service books every granted batch at its simulated bank, and [the limitations](../../../limitations.md#banking-service) name the one place that changes when a real bank is connected.
- The record of a payout no longer says why it refuses a body: the route of the batches answers 400 without one.
- A payout of 0.22.0 without an obligation is no longer proved by the request that names its debit, because the route that took such a request is gone. The worker proves it under the debit that the payment names, and the record of a refund under the debit of the refund. A payout that neither proves stays in `payout_obligation_unproven` with its reason.
- Every scheduled reconciliation decides a round, so it needs the control row of the payouts. While the row is missing, no slot is claimed. A reconciliation that is asked for still runs and ends, and every payout is refused with 503.
- The closures and the handovers that an environment made are rows nobody reads. They stay as evidence until 0.24.0.
- The rehearsal of the cutover no longer switches anything on. It checks that the services start again on the clock and pay by batch, and nothing checks the old order of the switches because there is none.

## When to decide again

When 0.24.0 is planned: the tables above, the worker `prove-payout-obligations` once no environment holds an obligation that is not proved, and `POST /ledger/bank-claims/paid-twice` once no environment runs payment-service of 0.22.0. When a real bank is connected: the place where a granted batch is booked.

## Links

- [Issue #1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [Decision 0320](0320-an-environment-on-0-23-0-does-not-go-back-to-the-old-payouts.md)
- [Decision 0322](0322-a-database-with-old-payouts-that-are-not-ended-does-not-start-and-the-ended-ones-are-kept-in-a-table-of-their-own.md)
- [Decision 0323](0323-the-sender-of-one-payout-for-each-payment-is-deleted.md)
- [Decision 0324](0324-the-value-files-switch-the-payouts-by-batch-on.md)
- [The order of the rollout](../../../runbooks/payouts-by-batch.md#the-order-of-the-rollout)
