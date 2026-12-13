# 0150. A caller voids a change the ledger cannot post and stops sending it again

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

Decision [0141](0141-an-entry-that-cannot-be-posted-has-its-own-error-and-a-row.md) gave an entry that cannot be posted the answer 500 `ENTRY_NOT_POSTABLE` and a row, and left the callers open: payment-service and remittance-service took it as any other 500 and sent the request again. [#546](https://github.com/chrysaor/jaypay-rs/issues/546) asks the callers to tell it apart.

The owner decided on 2026-12-13 that the part of [#546](https://github.com/chrysaor/jaypay-rs/issues/546) about the steps of the recharge saga moves to [#572](https://github.com/chrysaor/jaypay-rs/issues/572) in 0.20.0, where the saga leaves money-service, and that 0.19.0 makes payment-service and remittance-service read the code.

A review of the first design, which the owner brought, pointed out that an attempt that rolled back does not end the command. The request was not recorded, so once the defect is fixed the same request id applies, and a caller that took the 500 as a failure could fail a payment whose debit applies later.

## Options

1. Take `ENTRY_NOT_POSTABLE` as a final failure of the command.
2. Void the change under its request id and let the answer of the void decide, and leave a call that has no void to a person.
3. Keep sending the request again as with any other 500.

## Decision

Option 2.

- money-service adds `entryKey`, when the entry has one, and `reason` to the answer.
- A caller takes the code only from a 500 whose body names `ENTRY_NOT_POSTABLE`. Any other 500 is a fault as before.
- The debit of a payment and the debit and the credit of a remittance are voided at once under their request id, through `POST /money/decrease/void` and `POST /money/increase/void`. The void and the change claim the same request id, so they are ordered: a change that comes after the void answers status 4 and moves nothing, and a change recorded first makes the void answer `APPLIED`. `VOIDED` or `FAILED` fails the step, `APPLIED` takes it as done, and no answer leaves the step to the sweep as before.
- A credit of a remittance refunds the sender only after its void answered `VOIDED` or `FAILED`.
- A refund of a remittance is kept as refused with `ENTRY_NOT_POSTABLE` and listed for review, and the sweep leaves it. Try again and closing the refused refund ask the ledger under the same request id, and closing answers 503 `ENTRY_NOT_POSTABLE` and changes nothing while the defect lasts.
- A refund of a payment stays `REQUESTED` with `ledger_defect_at`, a column payment migration `0041` adds, and the sweep leaves it. Ask again clears it and asks the ledger under the same refund id. Every attempt clears it before it asks the ledger, and only the answer of the latest attempt, counted in `ledger_attempts`, sets it again.
- A payout is held with `ENTRY_NOT_POSTABLE`, and a run leaves the payment out until a person settles it again.
- payment-service keeps the mark of a refund in a column of its own and not in `refusal_reason`, because the release before reads an unknown `refusal_reason` as an error and an unknown `settlement_hold` as none.

## What we gave up

- A refund and a payout have no void, so they wait for a person, and the defect is fixed in the code of the ledger before the person acts. A refund of a payment cannot be closed meanwhile, so its payment, and for a refund after the payout every payout of its merchant, waits for the fix.
- A void that does not answer leaves the step to the sweep, which sends the change again and meets the same answer until the sweep gives up.
- The steps of the recharge saga still try a step that meets such an entry again by its message, until [#572](https://github.com/chrysaor/jaypay-rs/issues/572).
- While the release before runs beside this one, it reads a refund of a remittance refused with `ENTRY_NOT_POSTABLE` as `NOT_REFUNDABLE`, and its runs and its sweep still send a held payout and a marked refund of a payment again, which meet the same answer.

## When to decide again

- When the ledger answers each command with a state of its own that tells a defect, a refusal and a fault apart, so a caller no longer reads the code from the body of a 500.
- When a refund or a payout gets a void.
