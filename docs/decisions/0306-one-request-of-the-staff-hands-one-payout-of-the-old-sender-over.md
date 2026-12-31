# 0306. One request of the staff hands one payout of the old sender over

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

[Decision 0305](0305-a-handover-is-marked-at-the-payment-before-the-ledger-is-asked.md) gave payment-service a row that says a payout of the old sender is being handed over. Something has to write it, ask banking-service what the transfers prove, ask the ledger to take the payout over and keep the answer. Three services answer, and any of them can be silent or say no.

The third plan of the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) says that the owner decides and that the cutover stays stopped while nobody can be reached. A step that goes on by itself after a doubtful answer is against that.

## Options

1. A job that walks every payout of the old sender and hands over what it can.
2. One request of a staff member for one payment, which does every step it can and says where it stands. A request with the same run finishes what an earlier one left.

## Decision

Option 2, `POST /payment/old-payouts/{paymentId}/handover`. A run over many payments, when the cutover gets one, calls the same code for each payment.

- The order is fixed: the row, then the bank, then the ledger, then the end of the row. No transaction is open while another service is asked.
- The row is written only for a payment that is `PAID`, has an amount to send, is in no batch and has no row of `payout_preparation`, and whose attempts [are judged](0302-a-payout-of-the-old-sender-is-judged-by-all-its-attempts.md) `TO_HAND_OVER`. Anything else answers 409 and writes nothing. A payment without an attempt is not handed over here.
- A row belongs to the run that wrote it. Another run gets 409 with the id of that run and changes nothing.
- The bank is asked about exactly the attempts of the row. One transfer that moved ends the row as refused with `OLD_TRANSFER_MOVED`, also before the closure, because the records of this service said that nothing was sent and the bank says otherwise. A sender that is not closed, a transfer that proves nothing and a bank that does not answer leave the row as asked.
- The ledger is sent the values of the row, never the ones of the request, so every repeat is the same request to the ledger.
- A refusal of the ledger about the payout itself ends the row as refused with the reason of the ledger: `HANDED_OVER_OTHERWISE`, `NO_PAYOUT_RECORDED`, `PAYOUT_DIFFERS`, `RECORDED_FOR_A_BATCH`, `OF_ANOTHER_INCARNATION`, `COMMAND_DIFFERS`, `HAS_A_GRANT`, `SETTLED` and `CLAIMED_AS_PAID_TWICE`. A refusal about the state of the cutover, `SINGLE_GRANTS_NOT_CLOSED` and `PAYOUTS_NOT_STOPPED`, a reason this version does not know, an answer it cannot read, an answer for another run and no answer leave the row as asked. The list names the final ones, so a new reason of the ledger never ends a handover by accident.
- When the ledger took the payout, one statement sets `handed_over_at` to the time the ledger answered and gives the payment its row in `payout_preparation`. A row that ended as refused meanwhile gets neither.
- The route is for a staff member with the role `settlement-admin`, and the gateway has no route to it. It is not a route of the settlement site: opening it to a screen is a decision of its own.

Option 1 decides by itself for every payment at once. The plan wants the first handovers watched one by one.

## What we gave up

- A refused handover has no route that withdraws it. The payment waits for a person, and what that person can do is a later part.
- A payment the old sender quoted and never tried, the verdict `TO_ASK_THE_LEDGER`, is not handled here.
- The run id is a value the staff choose. Nothing checks yet that it names a run of the cutover, because the cutover has no table of runs.

## When to decide again

When the cutover gets its run over every merchant, and when the old sender is removed.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The route](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#post-paymentold-payoutspaymentidhandover), [the states](../flow-states.md#the-mark-of-a-handover-at-the-payment), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#the-handover-of-a-payout-at-the-payment)
