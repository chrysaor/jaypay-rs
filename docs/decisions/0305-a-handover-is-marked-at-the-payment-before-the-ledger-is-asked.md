# 0305. A handover is marked at the payment before the ledger is asked

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) hands a payout that the old sender started, and whose every attempt was proved not sent, to the batches. The ledger keeps the handover in its own table. payment-service owns the attempts, and three of its rules stand in the way:

- A payment goes into a batch only when it has no row in `payout_payment`. A payment that is handed over has one or more by definition.
- The old sender writes attempt n+1 after a refused attempt n, and so can a member of the staff with `POST /settlement/payouts/{id}/new-attempt`. Neither looked at anything that says "this payment is being handed over". An attempt written after the verdict was read is not in the list of attempts the ledger and the bank were asked about.
- The comparison with the ledger reads a payment that has an attempt by its attempts. After the handover the money leaves through a batch, and the comparison would report the batch movement as one nobody expected.

The stop of the staff at the ledger and the closure at the bank keep a late attempt from moving money. They do not keep it from being written, and a row written late makes the evidence of the handover incomplete.

## Options

1. Keep no state in payment-service and ask the ledger on each read whether a payment was handed over.
2. A column on `payment`.
3. A table of its own, one row for each payment, written before the ledger is asked and completed with its answer.

## Decision

Option 3, the table `old_payout_handover`.

- A row is the intent. It carries the run, the amount, the request ids of the attempts that were proved, the staff member and the reason. It is written before any other service is called, so a process that dies between the answer of the ledger and the local write leaves a row that says what to ask again, with the same values.
- `handed_over_at` is set when the ledger answered that it took the payout. `refused_as` and `refused_at` are set when it refused. A row with neither is an open question and is found by a query.
- From the moment the row exists, whatever its end, no new attempt is written for the payment: the claim of the old sender and the new attempt of the staff both look for the row. Each takes the row lock of the payment first, and the writer of the row will take the same lock, so the list of attempts in the row is the whole list. The lock is a statement of its own and the row is looked for in the next one: a statement that waited for the lock still reads the snapshot it began with, and would not see a row written while it waited.
- A new attempt of the staff locks the payout first and the payment second, the order the other operations on a payout use.
- Only a row with `handed_over_at` opens the payment to a batch and makes the comparison read it as prepared. An intent or a refusal changes neither.
- A refused row stays. A payment whose handover the ledger refused needs a person, and a silent new attempt after a refusal would hide that.

Option 1 puts a call to another service into the choice of the payments of a batch and into every claim of the old sender. Option 2 has no place for the attempts and the reason, and a nullable column on the largest table of the service is a rewrite of the rule for every reader.

## What we gave up

- Nothing writes the row yet. The runner that judges, asks the bank and the ledger and writes the row, and its route for the staff, are the next part. Until then the table is empty and every rule above reads "no row".
- A refused handover has no route that withdraws it. A person corrects it with the tools of the next part, or it stops the cutover.

## When to decide again

When the old sender and its tables are removed, the table goes with them.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The states](../flow-states.md#the-mark-of-a-handover-at-the-payment)
- [0302](0302-a-payout-of-the-old-sender-is-judged-by-all-its-attempts.md), [0301](0301-the-list-of-inputs-says-which-payout-goes-into-a-batch.md)
