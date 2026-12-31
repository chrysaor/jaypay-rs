# 0230. A reserved payout is matched only with the line its receipt names

## Release

0.22.0

## Status

accepted

## Context

The matching of the lines of the bank with the ledger, [0222](0222-an-entry-is-matched-only-by-the-request-its-family-names-and-the-rest-stays-open.md), gave the entry `confirmed:payout:<payment>` the `attempt_key` of its reservation as its request and closed it with the one open line of that request and amount. The bank transaction number of the line was stored with the match and compared with nothing. The ledger keeps the number the bank gave the payout in `payout_movement`, written with the confirmation in one transaction, and keeps a hold, a return and a cancellation of the payout in tables of their own.

So three orders of events closed a wrong pair. The bank corrects the statement before the first match and lists the same request and amount under number 101 where the receipt says 100. A hold of the evidence, [0226](0226-banking-reports-conflicting-payout-evidence-to-the-ledger.md), is committed before the match. A payout is returned before its first line is matched. The [runbook of the sender](https://github.com/chrysaor/jaypay-rs/blob/v0.22.0/docs/runbooks/payout-sender-cutover.md) asks for the comparison of the number before a sender is enabled, and no test matched a reserved payout at all.

The owner set the rule for every ordinary flow on 2026-12-24: it is closed only when the number of the business, the amount, the currency, the kind of the transaction and its final state all agree, and stays open when one of them is not known. Nothing restores the past to mend it, and no payout is enabled by this step. The design added the rest, and the owner accepted it with the three answers below: the spelling of a request id says nothing about its business. A payout confirmed the old way, without a reservation and a receipt, has no evidence and stays open. No table, column, state, migration, alert or setting is added.

Three questions were left to the owner, who answered them on the same day:

1. A hold that comes after the match leaves the match and the result of the day as they are. The hold stays in `payout_evidence_hold` and counts in the unresolved limit.
2. A pair that is refused is kept as `AMBIGUOUS` with the detail `ALLOCATION_CONFLICT` that exists, and gets no detail of its own.
3. A payout that was returned before its first match stays open, the first line and the entry of the confirmation included.

The design the owner approved gave these reasons for the first answer: the delivery of holds is off, a hold that comes from a changed statement is found by the review of a matched line already, a new detail would be a new state, and `ALLOCATED_LINE_CHANGED` would say that a line changed which did not.

## Options

1. Go on matching by the request and the amount alone.
2. Compare the pair with the receipt and the final state in the transaction that records the match.
3. Compare them when the walk gives the entry its request.

## Decision

Option 2. Option 1 closes the three orders above. Option 3 reads before a hold that comes between the walk and the match.

The rest was chosen in the PR, within those rules:

- The transaction that records a match calls `confirmed_movement`, the read of [the payout evidence](../../../testing.md#models), for each entry of the pair. When it answers, the match is recorded only if the pair has one line, the line carries the transaction number of the receipt, its request is the `attempt_key`, the amounts are those of the reservation and the currency is the same. The read itself answers only for a live obligation with its reservation, the confirmation of banking-service and both lines of the posting, and not after a hold, a return or a cancellation.
- When it does not answer and the entry confirms a payout, or the request is the `attempt_key` of a reservation, the match is refused. That holds a held, returned or cancelled payout open, and an entry of another kind that carries the request of a reserved payout. Whether a pair is of a payout is read from these rows and from the key the ledger gave its own entry, and never from the spelling of the request.
- A pair that is neither is matched as before.
- A refused pair is rolled back whole and judged `ALLOCATION_CONFLICT` on both sides. It is not tried again until the bank changes a line of the request, as every judged pair. When the bank then lists the number of the receipt and no other line of the request is open, the next look closes it.
- The read takes no lock of the payouts. The facts of a payout are only added, so one statement in the transaction of the match sees every hold committed before it, and a hold committed after it is the case of answer 1.
- Two lines of one request are not chosen between, as 0222 has it, also when one of them carries the number of the receipt.

Rule 8 of [0227](0227-each-day-of-the-matching-has-a-result-that-is-added-to-and-never-changed.md) and its sentence that every day with a confirmed payout is `DIFFERENCE` now hold for a payout without a reservation, and for a reserved one whose line does not agree with its receipt. A day whose reserved payouts are all matched can be `BALANCED`.

## What we gave up

- No flow of a release reserves a payout, so no day of a running system changes. The rule is held by tests on rows a fixture writes as the confirmation writes them, and the read is held by the tests of the confirmation itself.
- A hold after the match is not seen by the matching. The day of such a payout stays `BALANCED` when the statement does not change.
- The detail does not tell a wrong number from a hold or a return. The log names the refusal, and the tables of the payout say why.
- A held, returned or cancelled payout stays open for good: nothing clears a hold, and no rule closes the entry and the line of a return.
- A line of the receipt that comes on another day than a wrong line of the same request closes nothing, because the pass does not choose between two lines.
- Whether the number of a receipt and the number of a statement line are the same identifier at a real bank is not known. The pretend bank takes both from one row.

## When to decide again

Before the delivery of receipts or holds is enabled, when a person can close a review, when a rule closes the items of a return, and when a real bank is connected.

## Links

- [#687](https://github.com/chrysaor/jaypay-rs/issues/687), [#731](https://github.com/chrysaor/jaypay-rs/issues/731), [#732](https://github.com/chrysaor/jaypay-rs/issues/732)
- [0222](0222-an-entry-is-matched-only-by-the-request-its-family-names-and-the-rest-stays-open.md), [0226](0226-banking-reports-conflicting-payout-evidence-to-the-ledger.md), [0227](0227-each-day-of-the-matching-has-a-result-that-is-added-to-and-never-changed.md)
