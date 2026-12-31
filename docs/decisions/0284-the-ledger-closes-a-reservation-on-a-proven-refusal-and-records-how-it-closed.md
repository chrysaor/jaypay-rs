# 0284. The ledger closes a reservation on a proven refusal and records how it closed

## Release

0.23.0 (unreleased)

## Status

accepted, the wait of a refused payout for 0.24.0 superseded by [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md)

## Context

[0272](0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md) decided that a refusal of the bank is delivered to the ledger as proof that nothing moved and nothing will, and that the reservation then closes. The ledger could not take it: `POST /ledger/payouts/cancellations` answered 400 to every `outcome` but `CANCELLED`, so a refused payout counted as unresolved for good and, once a merchant had as many of them as its limit allows, kept every other payout of that merchant from leaving.

[0245](0245-release-unresolved-usage-on-a-proven-cancellation.md) says in its context that a refusal cannot establish a final result. That sentence and 0272 disagree as they read.

payment-service asks the ledger for the outcome of each claimed payment in every run. The ledger answered a confirmed or a returned payout and 409 for everything else, so a caller could not tell a closed payout from one that is still open.

## Options

- Close a refused reservation without recording that it was a refusal. The table then says only that the bank did not pay, and nobody can tell a merchant whether the account has to change.
- Keep the kind in banking-service only and let the ledger read it from there. The ledger would answer about its own reservation with the words of another service.
- Record the kind in the row that closes the reservation, and answer it.

## Decision

On 2026-12-28 the owner approved the kind as a column of the ledger.

`payout_cancellation` records how a reservation closed in `outcome`, `CANCELLED` or `REFUSED`. The route takes both, and checks a refusal exactly as it checks a cancellation: the verified direct caller, the live obligation, the reservation with its incarnation and both revisions, no confirmation, hold, movement or return, and a number of the bank that no other receipt uses. The gate is not read, so a reservation closes during a stop. A repeat is acknowledged only with the same number, the same revision and the same kind. A reservation has one closing row, so its unresolved usage is released once, and the charge of the round stays.

The sentence of 0245 means that a refusal cannot stand in for a cancellation. From 0272 on, a refusal that passes every check of 0245 is itself the final evidence. banking-service proves a refusal before it delivers one, [0285](0285-banking-service-delivers-a-proven-refusal-and-records-an-answer-of-the-bank-only-when-it-changes.md), and until it does the ledger is told of none.

`POST /ledger/payouts/outcome` answers 200 with `outcome` `REFUSED` or `CANCELLED` for a reservation that closed, with the number of the bank the closing names. It answers so only while the closing stands: the verified revision is that of the reservation, and no hold, movement, return or confirmation exists. A hold that arrives later makes the answer 409 again, and the reservation counts as unresolved again, as in 0245. The answer grants nothing.

Migration 0087 of money-service adds the column without a default, writes `CANCELLED` into every row there is, because the route took nothing else until now, and then sets `NOT NULL` and the check of the two values. The table is written only by this release: the released money-service 0.22.0 has no statement that inserts into it outside its test build, so the table is empty wherever 0.22.0 ran, and the migration holds its lock on an empty or a small table. That is why the constraint is validated in the same file and not left `NOT VALID`.

With 0.22.0 in the same environment: money-service of 0.22.0 only reads `payout_cancellation` with `EXISTS` and runs on the new schema. It does not count a closing, so after going back a closed reservation counts as unresolved again, which leaves less room and never more. A payment-service that does not know the two new outcomes, as that of 0.22.0, takes them as no outcome and sends the same preparation again, as it did for the 409. payment-service of this release reads them, [0286](0286-payment-service-reads-that-the-ledger-closed-a-payout-and-takes-it-to-no-sender.md).

## What we gave up

- The table is named after the cancellation and now holds refusals too.
- The code of the refusal, such as `NO_SUCH_ACCOUNT`, stays in `bank_evidence` of banking-service and is not copied to the ledger.
- A money-service built from `main` before this change cannot insert into the new schema and answers 503 to a cancellation until it is replaced. No release contains it.
- The money of a refused payout stays in the clearing account of the bank transfer until the payout is sent again under a new key, which is designed for 0.24.0.
- A reservation that closed is still asked about at the ledger in every run of payment-service, which stores nothing about the closing, see [0286](0286-payment-service-reads-that-the-ledger-closed-a-payout-and-takes-it-to-no-sender.md).

## When to decide again

When a refused payout is sent again under a new key, when the ledger has to answer the code of a refusal, or before a real bank is connected: which of its refusals are final is a matter of its contract, and a refusal that is not final must not reach the ledger.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The closing](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#post-ledgerpayoutscancellations) and [the outcome](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#post-ledgerpayoutsoutcome)
- [Final cancellation or refusal of a reserved payout](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/flow-states.md#final-cancellation-or-refusal-of-a-reserved-payout)
