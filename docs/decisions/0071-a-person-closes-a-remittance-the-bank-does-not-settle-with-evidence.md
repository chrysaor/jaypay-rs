# 0071. A person closes a remittance the bank does not settle, with evidence

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

Since [#280](https://github.com/chrysaor/jaypay-rs/issues/280), decision [0065](0065-a-remittance-asks-the-bank-about-its-transfer-before-it-sends-or-refunds.md), a remittance whose bank keeps answering that it still processes the transfer, or whose inquiry never reaches the bank, is listed and alerts, and nothing but an answer of the bank can end it. A person has no action. The owner does not accept a state that nothing can end, and decided that no state stays that only says "unknown" and none that nobody can end. [#298](https://github.com/chrysaor/jaypay-rs/issues/298) asks for a person to close such a remittance as paid or as not paid, with a reason and a reference to evidence, like a payout in [#279](https://github.com/chrysaor/jaypay-rs/issues/279).

## Options

- Close as not paid only when banking-service can void the transfer, and refuse with `BANK_CANNOT_VOID` otherwise. A transfer that reached the bank and got no answer could then only end by closing it as paid or by an answer of the bank, which leaves a state that nobody can end.
- Ask the bank to cancel the transfer, let a settled answer of the bank to that cancel decide, and let a person close it as not paid with a reason and a reference when the bank gives no such answer. This was chosen by the owner on 2026-12-07: the judgement of a person is a matter for the procedures of the company, and the money can be claimed back later, so a person keeps a way to end the remittance.

## Decision

- A `TRANSFERRING` remittance whose inquiry got `BEING_SENT`, `BANK_DID_NOT_ANSWER` or `BANKING_DID_NOT_ANSWER` is asked about by every sweep, without the limit of five, as one the bank still processes is. The first time the inquiry did not reach the bank is kept in `bank_unreached_since`, migration `0006`. After `REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS` it is listed with the reason `BANK_NOT_REACHED` and alerted as `RemittanceBankNotReached`.
- A remittance listed as `BANK_STILL_PROCESSING` or `BANK_NOT_REACHED` is closed by an operator or an admin through `POST /remittance/reviews/{remittanceId}/close-as-paid` or `/close-as-not-paid`, with a reason code, a reason and a reference, which both require. Any other remittance answers 409 `ACTION_DOES_NOT_FIT`.
- Both ask the bank once more first. A settled answer decides instead of the person, and the answer of the action says so with `decidedBy` `BANK`.
- Closed as paid confirms the transfer in the ledger and completes the remittance, the way an `APPLIED` answer does.
- Closed as not paid voids the transfer at banking-service as decision 0055 does. When the transfer reached the bank without an answer, banking-service asks the bank to cancel it. The pretend bank answers a cancel for certain: cancelled when it has not moved the money, after which it never moves it, and applied when it has. A settled answer of the bank decides instead of the person, and the answer of the action says `BANK_VOIDED` or `BANK_SAID_PAID`.
- When the bank does not answer the cancel, remittance-service calls `POST /banking/firmbanking/close-as-not-paid`. banking-service keeps the time in `closed_as_not_paid_at`, banking migration `0007`, never sends that transfer again and still asks the bank about it. Both calls send the staff member, the reason code, the reason and the reference of the action, and banking-service keeps them in `bank_transfer_closing`, banking migration `0008`, in the transaction that voids or closes the transfer, so who closed it is kept when remittance-service or payment-service dies before its own row ([#317](https://github.com/chrysaor/jaypay-rs/issues/317)). The sender is refunded, and the answer of the action says `CLOSED_WITHOUT_THE_BANK`. `BANK_CANNOT_VOID` is gone.
- The sweep keeps asking the bank about a remittance closed without the bank. When the bank answers later that it paid the receiver, the remittance keeps `REFUNDED` and is marked `paid_after_refund`, remittance migration `0007`, listed with the reason `REFUNDED_BUT_PAID`, counted by `jaypay_remittance_refunded_but_paid` and alerted as `RemittanceRefundedButPaid`. An operator ends it with `POST /remittance/reviews/{remittanceId}/acknowledge-refunded-but-paid` with a reason and a reference, after the money is claimed back.
- Each closing writes rows of `review_action` with the actions `CLOSE_AS_PAID` and `CLOSE_AS_NOT_PAID` in the transaction that changes the remittance, a row `STARTED` before the bank is asked, and a row with the outcome after.

## What we gave up

- A person can close as not paid a transfer that the bank later pays, so the money goes out twice. The system names each such remittance as `REFUNDED_BUT_PAID` and alerts, and claiming the money back from the receiver happens outside the system.
- A closing and an acknowledgement are done by one person, without an approval by amount. That is [#34](https://github.com/chrysaor/jaypay-rs/issues/34) and outside this decision.
- The time before a remittance whose inquiry does not reach the bank is listed is the same setting as for one the bank still processes.

## When to decide again

- When a real bank does not answer a cancel for certain.
- When [#34](https://github.com/chrysaor/jaypay-rs/issues/34) adds the second person to the actions in review.

## Links

- [#298](https://github.com/chrysaor/jaypay-rs/issues/298)
- [#317](https://github.com/chrysaor/jaypay-rs/issues/317)
