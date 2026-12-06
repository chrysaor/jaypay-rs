# 0071. A person closes a remittance the bank does not settle, with evidence

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

Since [#280](https://github.com/chrysaor/jaypay-rs/issues/280), decision [0065](0065-a-remittance-asks-the-bank-about-its-transfer-before-it-sends-or-refunds.md), a remittance whose bank keeps answering that it still processes the transfer, or whose inquiry never reaches the bank, is listed and alerts, and nothing but an answer of the bank can end it. A person has no action. The owner does not accept a state that nothing can end, and decided that no state stays that only says "unknown" and none that nobody can end. [#298](https://github.com/chrysaor/jaypay-rs/issues/298) asks for a person to close such a remittance as paid or as not paid, with a reason and a reference to evidence, like a payout in [#279](https://github.com/chrysaor/jaypay-rs/issues/279).

## Options

Only one was recorded: the issue names the two actions, the inquiry before them and the void of decision [0055](0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md) before a refund.

## Decision

- A `TRANSFERRING` remittance whose inquiry got `BEING_SENT`, `BANK_DID_NOT_ANSWER` or `BANKING_DID_NOT_ANSWER` is asked about by every sweep, without the limit of five, as one the bank still processes is. The first time the inquiry did not reach the bank is kept in `bank_unreached_since`, migration `0006`. After `REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS` it is listed with the reason `BANK_NOT_REACHED` and alerted as `RemittanceBankNotReached`.
- A remittance listed as `BANK_STILL_PROCESSING` or `BANK_NOT_REACHED` is closed by an operator or an admin through `POST /remittance/reviews/{remittanceId}/close-as-paid` or `/close-as-not-paid`, with a reason code, a reason and a reference, which both require. Any other remittance answers 409 `ACTION_DOES_NOT_FIT`.
- Both ask the bank once more first. A settled answer decides instead of the person, and the answer of the action says so with `decidedBy` `BANK`.
- Closed as paid confirms the transfer in the ledger and completes the remittance, the way an `APPLIED` answer does.
- Closed as not paid voids the transfer at banking-service as decision 0055 does, and refunds the sender only once the transfer is void. It refuses with `BANK_CANNOT_VOID`, and refunds nothing, when banking-service cannot void the transfer.
- Each closing writes rows of `review_action` with the actions `CLOSE_AS_PAID` and `CLOSE_AS_NOT_PAID` in the transaction that changes the remittance, a row `STARTED` before the bank is asked, and a row with the outcome after.

## What we gave up

- banking-service cannot void a transfer it already sent to the bank, so closing as not paid is refused for most transfers that reached the bank, and only closing as paid or an answer of the bank ends such a one.
- A closing is done by one person until [#34](https://github.com/chrysaor/jaypay-rs/issues/34).
- The time before a remittance whose inquiry does not reach the bank is listed is the same setting as for one the bank still processes.

## When to decide again

- When banking-service can ask the bank to cancel a transfer it sent.
- When [#34](https://github.com/chrysaor/jaypay-rs/issues/34) adds the second person to the actions in review.

## Links

- [#298](https://github.com/chrysaor/jaypay-rs/issues/298)
