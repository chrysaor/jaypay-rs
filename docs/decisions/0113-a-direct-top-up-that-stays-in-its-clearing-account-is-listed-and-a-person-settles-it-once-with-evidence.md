# 0113. A direct top-up that stays in its clearing account is listed, and a person settles it once with evidence

## Release

0.17.0 (unreleased)

## Status

accepted

## Context

A top-up through `POST /money/increase` adds to the wallet of a member with no bank transfer, and the ledger debits `DIRECT_TOP_UP_CLEARING` under the request id of the top-up. Nothing credits that account, so each item stayed open and only its age grew, in a gauge with no alert. The account is not `BANK`, so the comparison with the balance of the bank does not see it. Issue #428 asks how a payment service clears such an account, and for an alert, a list and a settlement by a person with a reason and evidence.

What the sources on clearing and suspense accounts agree on: the account is temporary and returns to 0, items are aged one by one and not as a net balance, each open item has an owner, an explanation and evidence, an unmatched line of the bank statement is what an item is matched with, and who may reclassify an item is restricted and approved. The rules for a firm that holds the money of customers ask for a reconciliation each business day.

## Decision

- An item is one owner of `DIRECT_TOP_UP_CLEARING` whose lines do not add up to 0. `GET /ledger/clearing/direct-top-ups` lists them oldest first with the member, the amount and the age, and the Reviews page of the admin site shows them.
- The alert `DirectTopUpNotCleared` fires when the oldest item is open for more than an hour, the limit of the two other clearing accounts. No bank transfer is on its way for such an item, so a longer wait brings nothing.
- `POST /ledger/clearing/direct-top-ups/{requestId}/settle` closes an item with one of two outcomes. `RECEIVED_BY_THE_BANK` debits `BANK`: the money is in the company account, and the evidence is the line of the statement. `WRITTEN_OFF` debits `ADJUSTMENTS`: the money never came and the company carries it.
- It is an adjustment entry under the key `direct-top-up-settlement:<requestId>`, so the ledger takes it once, with a row of `ledger_adjustment` for the staff member, the reason and the evidence, and the approval by amount of decision 0077.

## What we gave up

- The system does not match an item with a line of the statement. A person reads the statement and names the line.
- A settlement does not take the money back from the wallet of the member. A member who keeps money that never came is written off, or corrected with `POST /ledger/adjustments`.
- An item whose lines add up to less than 0, which only an adjustment by hand can cause, is listed and is not settled here. `POST /ledger/adjustments` closes it.
- The limit of an hour is a constant of the alert and of the admin page, not a setting.
