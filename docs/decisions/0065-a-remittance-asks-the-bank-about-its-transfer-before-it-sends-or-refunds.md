# 0065. A remittance asks the bank about its transfer before it sends or refunds

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

Since [#256](https://github.com/chrysaor/jaypay-rs/issues/256), decision [0055](0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md), a refund by hand of a remittance whose bank transfer was asked and not answered is refused with `BANK_ANSWER_UNKNOWN`, and the remittance stays on the review list while the bank does not answer. Decision 0055 gave that up: no person could end such a remittance. [#278](https://github.com/chrysaor/jaypay-rs/issues/278), decision [0062](0062-banking-service-asks-the-bank-about-a-transfer-without-sending-it.md), added `POST /banking/firmbanking/inquire`, which asks the bank about a transfer without sending it and names each answer, and no flow called it. The owner decided on 2026-12-06 that no state stays that only says "unknown": each situation gets a named state and a handling, a refusal of the bank carries its reason, and a refusal whose money moved is kept apart from one whose money did not. [#280](https://github.com/chrysaor/jaypay-rs/issues/280) asks for the remittance to be built on the inquiry.

## Options

Only one was recorded: the issue names the inquiry of #278 and what each answer does.

## Decision

- A repeat of the request, the sweep and a retry in review ask the bank about a `TRANSFERRING` remittance before they send anything. Only the run that turned the remittance to `TRANSFERRING` sends without asking, because nothing was sent before it.
- `APPLIED` completes the remittance once the ledger confirmed the transfer. `REFUSED` and `NEVER_RECEIVED` refund the sender, and the code and the words of a refusal are kept on the row. `REFUSED_BUT_MOVED`, and an answer of the transfer route with `bankDecision` `REFUSED` and `moneyMoved` `true`, complete the remittance without a refund, mark it as a mismatch with the bank, and list it for review with the reason `BANK_ANSWER_MISMATCH` until a person confirms it with a reason and the reference of the evidence, `POST /remittance/reviews/{remittanceId}/confirm-bank-mismatch`. `STILL_PROCESSING` waits and is asked again by every sweep, without the limit of five, and after `REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS`, 3600 by default, it is alerted and listed with the reason `BANK_STILL_PROCESSING`. `BEING_SENT`, `BANK_DID_NOT_ANSWER` and no answer of banking-service change nothing but the stored answer and its time, and the next sweep asks again. `NO_TRANSFER` sends the transfer under the same request id.
- The row of `remittance` keeps the last answer: `bank_answer`, `bank_answered_at`, `bank_processing_since`, `bank_refusal_code`, `bank_refusal_message` and `bank_answer_mismatch`, added by migration `0005`. The status change and the answer are one `UPDATE`.
- What changed from decision 0055: a refund by hand of a `TRANSFERRING` remittance asks the bank first. It refunds after `REFUSED`, `NEVER_RECEIVED` or no transfer, through the void of 0055, and completes the remittance after `APPLIED` or `REFUSED_BUT_MOVED`. It is refused with `BANK_ANSWER_UNKNOWN` only while the bank says it still processes the transfer, the transfer is being sent, or the bank cannot be reached, and the outcome in `review_action` names which: `BANK_STILL_PROCESSING`, `TRANSFER_BEING_SENT` or `BANK_NOT_REACHED`. The outcome `BANK_ANSWER_UNKNOWN` is no longer written. Rows that hold it stay as they are.

## What we gave up

- A transfer the bank keeps saying it processes is asked about every 30 seconds for as long as the bank says so, and only the answer of the bank ends it. A person sees it in the list and in the alert, and cannot end it.
- A confirmation of a mismatch records that a person checked it. It moves no money and is done by one person until [#34](https://github.com/chrysaor/jaypay-rs/issues/34).
- An inquiry is one more call to banking-service before each repeat of a `TRANSFERRING` remittance, and a refund by hand of one that the bank applied asks twice, once in the refund and once when the remittance is carried on.
- A payout and a top-up do not ask the bank yet, [#279](https://github.com/chrysaor/jaypay-rs/issues/279).

## When to decide again

- When the bank keeps a transfer as still processing for longer than a person can wait, and a way to end it by hand is needed.
- When [#34](https://github.com/chrysaor/jaypay-rs/issues/34) adds the second person to the actions in review.

## Links

- [#280](https://github.com/chrysaor/jaypay-rs/issues/280)
- [#278](https://github.com/chrysaor/jaypay-rs/issues/278)
- [#256](https://github.com/chrysaor/jaypay-rs/issues/256)
- [#279](https://github.com/chrysaor/jaypay-rs/issues/279)
