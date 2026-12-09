# 0055. A refund by hand voids the credit or the transfer first

## Release

0.14.0

## Status

accepted

## Context

A refund by hand of a remittance in the review list, decision [0050](archive/0001-0050/0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md), did not ask whether the money had arrived. When the credit of the receiver or the bank transfer was applied and only its answer was lost, the refund paid the sender back as well. [#256](https://github.com/chrysaor/jaypay-rs/issues/256) reported it, and a test of [#250](https://github.com/chrysaor/jaypay-rs/issues/250) reproduced it for a member and for a bank account. Decision 0050 named [#34](https://github.com/chrysaor/jaypay-rs/issues/34), the second person, for it. The issue says that a second person does not help: neither of them can see whether the money arrived, because no route of money-service or banking-service answered that for a request id.

## Options

- Void, then refund: before the refund, the service that would apply the credit or the transfer stores that its request id is void.
- Ask, then refund: ask that service whether the request id was applied, and refund when it was not.

## Decision

The owner chose void, then refund, on 2026-12-06. Asking was not taken because a request that arrives right after the question would still be applied.

- A request that ended is never applied a second time, whatever arrives after it. The void and the apply decide on the same row, so exactly one of them wins.
- money-service has `POST /money/increase/void`. It stores a `wallet_change` row with the status `VOIDED` under the request id, through the same insert on the primary key that an increase takes its id with, and writes no ledger entry. An increase that arrives later under the id answers with the status `4` and moves no money.
- banking-service has `POST /banking/firmbanking/void`. It stores a `CANCELLED` row under the request id, the status a rolled back charge already has, or turns a `PENDING` row to `CANCELLED` with one `UPDATE` that only changes a row with `asks = 0` and no lease. The lease of decision [0053](0053-a-lease-on-the-row-lets-one-request-send-a-transfer.md) only takes a `PENDING` row, so a transfer either takes the lease or is void.
- Both answer 200 with `outcome`: `VOIDED`, `FAILED` for a request that was refused and moved nothing, or `APPLIED`. banking-service answers `BANK_ANSWER_UNKNOWN` for a transfer it may have asked the bank about, `asks > 0` or a lease that is held: it cannot be voided until the answer of the bank is known, and can only be asked again.
- remittance-service voids `remittance-<remittanceId>-increase` at money-service for a `DEBITED` remittance to a member, and `remittance-<remittanceId>-transfer` at banking-service for a `TRANSFERRING` one. A `DEBITED` remittance to a bank account has sent no transfer, and the status change of the refund is what stops it from starting one. A `REFUNDING` remittance has nothing to void.
- It refunds only after `VOIDED` or `FAILED`. On `APPLIED` it refuses the refund with `REMITTANCE_ARRIVED` and carries the remittance on to `COMPLETED`. On `BANK_ANSWER_UNKNOWN` it refuses, and the answer and the review list say why. Without an answer to the void it refuses with `VOID_NOT_CONFIRMED`, changes nothing, and the refund can be sent again.
- A refund by hand writes a row of `review_action` with the outcome `STARTED` and the request id it voids before it calls, and a second row with the outcome after the answer: `ACCEPTED`, `ARRIVED`, `BANK_ANSWER_UNKNOWN` or `VOID_NOT_CONFIRMED`. A refused refund is in the table as an accepted one is.

## What we gave up

- The void is committed in another service before the remittance changes. A refund that stops between the two leaves a remittance that still reads `DEBITED` or `TRANSFERRING` and can only be refunded, by the next refund by hand or by the next try, which the voided id refuses. The `STARTED` row says who started it and why.
- A refund by hand writes two rows where it wrote one.
- A bank transfer whose answer is not known stays in the list until the bank answers a repeat. No person can end it. Decision [0065](0065-a-remittance-asks-the-bank-about-its-transfer-before-it-sends-or-refunds.md) changed this: a refund by hand asks the bank first, and is refused only while the bank says it still processes the transfer, it is being sent or the bank cannot be reached.
- A `PENDING` row of `bank_transfer` that the Java version wrote keeps `asks = 0` whatever happened, so banking-service voids it although the bank may have been asked.
- The void routes check no caller, as the other routes between the services. The gateway does not route them.
- A version of money-service before this one cannot read a `wallet_change` row with the status `VOIDED` and answers 500 for its request id.

## When to decide again

- When a real bank offers a way to cancel or to look a transfer up, which would let a transfer with an unknown answer end.
- When [#34](https://github.com/chrysaor/jaypay-rs/issues/34) adds the second person to the actions in review.

## Links

- [#256](https://github.com/chrysaor/jaypay-rs/issues/256)
- [#250](https://github.com/chrysaor/jaypay-rs/issues/250)
- [#244](https://github.com/chrysaor/jaypay-rs/issues/244)
- [#34](https://github.com/chrysaor/jaypay-rs/issues/34)
