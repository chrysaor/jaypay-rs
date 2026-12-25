# 0090. A refund the ledger refuses is named, and closed by a person with evidence

## Release

0.15.0

## Status

accepted

## Context

A remittance in `REFUNDING` asks money-service for `POST /money/refund`. When money-service answered 409 `NOT_REFUNDABLE`, remittance-service read it as no answer: the sweep asked five more times, got the same refusal, and the remittance stayed in the review list as `SWEEP_GAVE_UP`. Trying again got the same refusal, so nothing could end it, and the list did not say that the ledger had refused. This is gap 4 of [flow-states.md](../../../flow-states.md) and [#264](https://github.com/chrysaor/jaypay-rs/issues/264). The issue asks for the entry to say why the refund is refused, and for either an action that closes it with a reason and evidence, or a final state that it reaches by itself when the refusal means there is nothing to refund. The owner does not accept a state that nothing can end, nor a way to close one without checking the fact that the service can check.

## Options

- Keep the refusal as it is and add an action that closes the remittance. The list would still not say why, and a refusal that means the sender already has the money would need a person.
- Name the reasons of the refusal in money-service, end the remittance by itself when the reason means nothing is left to refund, and give a person an action for the rest. This was chosen by the agent that implemented the issue, because the issue asks for both and the reasons differ in what they mean for the sender.
- Close into `REFUNDED`. The status would then say that the sender has the money back when the ledger says it does not. A status of its own was chosen by the agent instead.
- Put the closing behind the approval by amount of decision [0077](0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md). That decision covers actions that move money without an answer of the bank. The closing moves no money, like `confirm-bank-mismatch` and `acknowledge-refunded-but-paid`, so the agent left it outside.

## Decision

- money-service adds `reason` to its 409 `NOT_REFUNDABLE`: `NO_DECREASE`, `DECREASE_NOT_APPLIED`, `ALREADY_REFUNDED` with the request id that refunded in `refundedBy`, `REFUNDED_IN_PART` and `NOT_WAITING_FOR_THE_BANK`. `error` and `message` stay as they were.
- remittance-service reads the refusal as an answer. It keeps the reason in `refund_refusal`, the first time in `refund_refused_at` and the other request id in `refunded_by_request_id`, remittance migration `0009`. A refusal without a reason that this version reads is kept as `NOT_REFUNDABLE`. A refund that answers with the status of a failed or void change is kept the same way.
- `ALREADY_REFUNDED` means the debit was given back whole by another request, so the remittance ends as `REFUNDED` by itself.
- Every other reason leaves the remittance in `REFUNDING`. The sweep no longer picks it, and it is listed at once with the reason `REFUND_REFUSED`, counted by `jaypay_remittance_refunds_refused` and alerted as `RemittanceRefundRefused`. It is no longer counted as given up.
- `retry` asks the ledger once more. `POST /remittance/reviews/{remittanceId}/close-refused-refund` needs a reason code, a reason and a reference, writes a `STARTED` row of `review_action`, and asks the ledger for the refund once more. When the ledger takes it the remittance is `REFUNDED` with the outcome `LEDGER_REFUNDED`. When it answers `ALREADY_REFUNDED` the remittance is `REFUNDED` with that outcome. When it still refuses, the remittance ends in the new final status `REFUND_CLOSED` with the outcome `REFUND_CLOSED`. When it does not answer, the action answers 503 `REFUND_NOT_CONFIRMED`, writes that outcome and changes nothing, so no closing happens without the answer of the ledger.
- The closing fits only `REFUND_REFUSED`, and `refund`, the two closings of a transfer and the two confirmations do not fit it.
- A remittance in `REFUND_CLOSED` that was closed without the bank earlier is still asked about by the sweep and listed as `REFUNDED_BUT_PAID` when the bank pays.

## What we gave up

- `REFUND_CLOSED` is a status that 0.14.0 does not read. After a rollback to 0.14.0 the history of a sender with such a remittance answers 500 until the newer version runs again. The status `VOIDED` of decision [0055](../0.14.0/0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md) has the same cost. Closing into `REFUNDED` would avoid it and would say something untrue.
- The sender of a remittance in `REFUND_CLOSED` stays debited in the ledger. remittance-service does not check what the reference names. Money for the sender goes through `POST /ledger/adjustments`, which waits for approval by amount.
- One person closes at any amount.
- While money-service is down a refused refund cannot be closed.

## When to decide again

- When the closing should give the sender the money in the same action, which makes it an action on money under decision 0077.
- When a reason of the ledger turns out to be a fault of the ledger that a repair of the ledger should end instead of a person.

## Links

- [#264](https://github.com/chrysaor/jaypay-rs/issues/264)
- Decisions [0050](../0.14.0/0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md), [0055](../0.14.0/0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md), [0071](../0.14.0/0071-a-person-closes-a-remittance-the-bank-does-not-settle-with-evidence.md) and [0077](0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md)
