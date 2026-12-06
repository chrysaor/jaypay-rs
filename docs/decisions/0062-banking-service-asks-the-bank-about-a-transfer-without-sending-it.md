# 0062. banking-service asks the bank about a transfer without sending it

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

A transfer whose answer from the bank was lost stayed `PENDING` with `asks > 0`: asked, answer unknown. The only way to learn more was to send the same request again, and to the bank a request it sees for the first time is a transfer. So nothing could ask whether a transfer landed without the risk of sending money, and the flows kept a state that only says "unknown": a payout `UNCONFIRMED`, and a remittance whose refund by hand is refused with `BANK_ANSWER_UNKNOWN`, decision [0055](0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md). [#278](https://github.com/chrysaor/jaypay-rs/issues/278) asked for an inquiry.

## Options

Only one was recorded. The owner decided on 2026-12-06 that no state stays that only says "unknown", and that every situation gets a state of its own and a way to handle it, even where a real bank would behave differently from the fake one. The same day the owner added that a refusal of the bank carries its reason, with a design that answers it, and that a refusal is told apart as refused and paid, or refused and not paid.

## Decision

- The bank port has an inquiry by request id that sends nothing. The bank answers that it never received the request, or that it received it, with two answers apart: its decision, accepted or refused, and whether the money moved. A refusal carries a code and the text of the bank. The codes are `NO_SUCH_ACCOUNT`, `ACCOUNT_SUSPENDED`, `LIMIT_EXCEEDED`, `HOLDER_MISMATCH`, `BANK_ERROR` and `OTHER`. The answer of a send carries the same refusal.
- `POST /banking/firmbanking/inquire` with `requestId` asks the bank and settles the row in one `UPDATE`:

  | The bank answers | Row | `inquiry_answer` and `outcome` |
  | --- | --- | --- |
  | accepted, moved | `SUCCEEDED` | `LANDED`, `APPLIED` |
  | refused, not moved | `FAILED`, `failure_reason` `BANK_REFUSED`, with the refusal | `REFUSED` |
  | refused, moved | `REFUSED_BUT_MOVED`, with the refusal | `REFUSED_BUT_MOVED` |
  | accepted, not moved yet | stays `PENDING` | `STILL_PROCESSING` |
  | never received | `FAILED`, `failure_reason` `NEVER_RECEIVED` | `NEVER_RECEIVED` |

  The row keeps the decision in `bank_decision`, whether money moved in `money_moved`, the refusal in `refusal_code` and `refusal_message`, and the time and the answer of the inquiry in `inquired_at` and `inquiry_answer`, columns that a migration adds.
- `REFUSED_BUT_MOVED` is final and never sent again. The answer of a firm banking request under its id says `transferStatus` `SUCCEEDED`, so a caller that reads only that field treats it as paid, and `bankDecision` `REFUSED` with `moneyMoved` `true`, so a caller can tell it apart as paid against the word of the bank. The gauge `jaypay_bank_transfers_refused_but_moved` counts such rows, and the alert `BankTransferRefusedButMoved` fires while it is above 0.
- An inquiry and a send of the same transfer do not run at once: the inquiry takes the lease of the row, decision [0053](0053-a-lease-on-the-row-lets-one-request-send-a-transfer.md), without counting an ask, and stores the answer only while that lease is still its own.
- A transfer the bank never received cannot land later: the `UPDATE` that stores the answer makes the row `FAILED`, and a send only takes a `PENDING` row, the way the void of [#256](https://github.com/chrysaor/jaypay-rs/issues/256) closes an id.
- An inquiry the bank does not answer changes nothing and answers `BANK_DID_NOT_ANSWER`. A row that is already final is answered from the row without asking the bank, a `CANCELLED` one as `VOIDED`. An id without a row answers `NO_TRANSFER` and stores nothing. An inquiry that finds the lease held by a send for 5 seconds answers `BEING_SENT`. Every answer is 200 with `requestId` and `outcome`, as the void answers, because the HTTP client the services share reads only the body of a success.

## What we gave up

- The fake bank keeps what it received in the table `pretend_bank_received_transfer` of the database of banking-service, so a restart does not make it answer a transfer it accepted as never received. A real bank keeps its own records.
- An inquiry trusts the lease as a send does. Since [#321](https://github.com/chrysaor/jaypay-rs/issues/321), an inquiry that hears never received asks the bank to cancel the id before it closes it, so a send that stalled past its lease is refused when it reaches the bank, and a bank that does not answer the cancel leaves the transfer `PENDING`.
- A refusal that a send gets is stored as not moved, because only an inquiry answers whether the money moved.
- A version of banking-service before this one cannot read a row stored as `REFUSED_BUT_MOVED` and answers 500 for its request id.
- No list and no action of the admin console shows a `REFUSED_BUT_MOVED` transfer, only the alert. The flows that send transfers do not call the inquiry yet.

## When to decide again

- When a real bank is called, whose inquiry may answer differently from the fake one.
- When [#279](https://github.com/chrysaor/jaypay-rs/issues/279) and [#280](https://github.com/chrysaor/jaypay-rs/issues/280) let payment-service and remittance-service ask.

## Links

- [#278](https://github.com/chrysaor/jaypay-rs/issues/278)
- [#279](https://github.com/chrysaor/jaypay-rs/issues/279)
- [#280](https://github.com/chrysaor/jaypay-rs/issues/280)
- [#256](https://github.com/chrysaor/jaypay-rs/issues/256)
- [#274](https://github.com/chrysaor/jaypay-rs/issues/274)
