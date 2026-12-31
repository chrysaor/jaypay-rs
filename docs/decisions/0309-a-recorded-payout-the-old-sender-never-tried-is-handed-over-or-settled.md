# 0309. A recorded payout the old sender never tried is handed over or settled

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The old sender sets the amount of a payout, records it at the ledger, sets `payout_posted_at` and only then writes its first attempt, after it read the payout control once more. A payout that an offset takes whole gets no attempt at all and is settled after the record. A run that ended between the record and the attempt, or that found the payouts stopped at the second read, leaves a payment that is `PAID`, has `payout_posted_at` and has no row in `payout_payment`.

[0307](0307-a-payout-the-old-sender-never-tried-is-raised-with-the-mark-of-a-handover.md) answered 409 with `TO_ASK_THE_LEDGER` for such a payment and left it to a person. A person has nothing to do with it: the old sender is closed, the batches take a payment only with a row in `payout_preparation`, and the ledger refuses to record for a batch a payout it recorded as a single one. 0307 also left out a payout of zero that was never recorded.

The ledger does not judge a handover by its attempts. It refuses a payout that has a reservation or an evidence hold, a confirmation, a return or a claim, and it keeps the attempts as evidence and to recognise the same request. It takes a handover only with one to a hundred attempts and an amount above zero.

## Options

1. Leave the payment to a person, as 0307 did.
2. Let the ledger take a handover without attempts and with the amount zero.
3. Hand a payout that sends money over with the request id its first attempt would have had, and settle a payout that sends nothing at payment-service.
4. Let the run of the batches settle every such payout of zero by itself.

## Decision

Option 3. It supersedes the last point of the decision of 0307, that a payment without an attempt whose `payout_posted_at` is set waits for a person, and its last point of what was given up, that a payout of zero is not raised. money-service does not change.

- A payment without an attempt, with `payout_posted_at` and money to send gets its row in `old_payout_handover` with `settlement-<paymentId>` as its one attempt. From there it is a handover of [0306](0306-one-request-of-the-staff-hands-one-payout-of-the-old-sender-over.md): the bank has to prove that number not sent after the closure, and the ledger takes the payout over or refuses it. A second attempt has another request id and is written only after a first one, so the first id is the only one the bank could hold for a payment without a row.
- A payment without an attempt, with `payout_posted_at` and nothing to send gets a row with no attempt and the amount zero. The evidence is `payout_posted_at`, which is set only when the ledger answered that it recorded the quote in force, and the answer of `GET /ledger/payout-batches/recorded/{paymentId}` that the ledger holds something. The bank is not asked, and neither the stop nor the closures are asked for, because the ledger grants no transfer for a payout that sends nothing. No answer leaves the row asked. The answer that the ledger holds nothing ends the row as refused, `LEDGER_HOLDS_NOTHING_OF_THE_PAYOUT`. The amounts are compared by the pass that compares the payouts of the two services.
- The payment is then locked, set to `SETTLED` under the conditions the batches use for a payout an offset took whole, and the row is ended, in one transaction. A payment somebody else settled meanwhile ends the row the same way. The answer is `SETTLED`.
- The flow of the settlement gets `SETTLEMENT_STARTED`, `MERCHANT_PAID_OUT` and `PAYMENT_SETTLED` after the commit, and again on every later answer `SETTLED`, so a step lost after the commit is sent by the same request. event-flow-service keeps a step once.
- A payment of zero that nobody recorded is raised as in 0307. Payment migration `0076` lets a row without attempts carry the amount zero.
- A raised row and a settled row both have no attempt, and both can have the amount zero. The row in `payout_preparation`, which a raise inserts and a settlement refuses to find, tells them apart.

Option 1 leaves a state nobody can end. Option 2 changes the ledger, its route and its table to accept a list that proves nothing, where the request id that was never used can be proved. Option 4 has no staff member, no reason and no read of the ledger for a correction of the cutover, and a merchant with nothing else due is never visited.

## What we gave up

- The attempts of a row no longer say that a row of `payout_payment` exists. A row with `settlement-<paymentId>` and a payment without attempts is a payout that was recorded and never tried.
- A settlement reads the ledger and then settles in another transaction, and it reads only whether the ledger holds anything, not the amounts. A payment whose amounts differ at the ledger is settled here and found by the comparison of the two services.
- A raised row and a settled row are told apart by a row of another table and not by a column of their own.
- A refused handover still has no route that withdraws it. A payment whose `payout_posted_at` is set after its row was written as one to raise, by an answer of the ledger that arrived late, ends as refused with `LEDGER_HOLDS_THE_PAYOUT` when it sends money, and it waits for a person who has no command for it. The runbook takes the old sender down before the first handover, so no late answer arrives, and that is an order of steps and not a check.
- The steps of the flow are sent again on every repeated answer, so the topic carries copies that the reader drops.

## When to decide again

When a refused handover gets a route that withdraws it, or when the old sender and its tables are removed.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The route](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#post-paymentold-payoutspaymentidhandover), [the states](../flow-states.md#the-mark-of-a-handover-at-the-payment), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#the-handover-of-a-payout-at-the-payment)
