# 0050. A remittance the sweep gave up on is refunded by hand, with a coded reason and a kept audit row

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

The sweep of remittance-service stops after its attempts and leaves the remittance `REQUESTED`, `DEBITED`, `TRANSFERRING` or `REFUNDING`. An alert says so, and nothing let a person finish it except a change in the database. [#208](https://github.com/chrysaor/jaypay-rs/issues/208) asked for a list and for actions with an audit row. The owner asked on 2026-12-06 for a way to resolve by hand that leaves evidence that a person refunded a remittance that did not go through, with a reason such as a refund for a system fault, and asked to follow the common practice of the industry where one exists.

## Options

What a person can do:

- Try again only.
- Try again, and refund the sender.
- Try again, refund, and mark as completed without a call.

What the record holds:

- A free reason and the staff member, as decision [0049](0049-an-operator-settles-a-recharge-that-needs-review-with-a-reason-and-an-audit-row.md) has.
- A reason code from a fixed list, a free reason, an optional reference to the evidence, the status before the action and the staff member, in a table that refuses updates and deletes.

A second person:

- The refund needs the approval of a second person now.
- One person now, and the approval comes with [#34](https://github.com/chrysaor/jaypay-rs/issues/34).

## Decision

- A person tries a remittance again or refunds the sender. The refund turns the remittance to `REFUNDING` and goes through the refund of money-service with the request id `remittance-<remittanceId>-refund`, so the money moves by a ledger entry and a repeat refunds once.
- A remittance that is still `REQUESTED` is not refunded, because nobody knows whether the sender was debited. It is tried again.
- Nothing marks a remittance as completed without the call that completes it.
- Every action carries a reason code, `SYSTEM_FAULT`, `CONFIRMED_WITH_THE_OTHER_SIDE`, `CUSTOMER_REQUEST` or `OTHER`, a reason, and an optional reference. The row in `review_action` is written in the transaction that changes the remittance, and a trigger refuses updates and deletes of the table.
- `operator` and `admin` act, as in 0049. One person refunds. The second person and a limit by amount come with #34.

## What we gave up

- Until #34, one operator refunds alone. A refund of a remittance whose credit or bank transfer did happen pays the amount twice, and only the audit row says who did it.
- The trigger stops a change through the application and by mistake. A database owner can drop it.
- A remittance stuck `REQUESTED` while money-service stays down has no way out of the list.
- The top-ups of 0049 still take a free reason only.

## When to decide again

- With #34: the approval of a second person and a limit by amount for a refund by hand.
- When the audit rows must hold against a database owner: a copy outside the database.

## Links

- [#208](https://github.com/chrysaor/jaypay-rs/issues/208)
- [#34](https://github.com/chrysaor/jaypay-rs/issues/34)
- [0049](0049-an-operator-settles-a-recharge-that-needs-review-with-a-reason-and-an-audit-row.md)
