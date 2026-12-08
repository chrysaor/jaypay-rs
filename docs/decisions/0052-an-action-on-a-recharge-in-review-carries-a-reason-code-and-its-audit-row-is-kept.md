# 0052. An action on a recharge in review carries a reason code, and its audit row is kept

## Release

0.14.0

## Status

accepted

## Context

Decision [0049](archive/0001-0050/0049-an-operator-settles-a-recharge-that-needs-review-with-a-reason-and-an-audit-row.md) gave the actions on a recharge in review a free reason and a row in `review_action`. Decision [0050](archive/0001-0050/0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md) then set, for a remittance, what a record of an action by hand holds: a reason code, a reason, an optional reference, and a table that refuses updates and deletes. The owner asked for the practice of the industry on these records and approved that shape in [#208](https://github.com/chrysaor/jaypay-rs/issues/208).

## Options

- Leave the recharge with its free reason.
- Give the recharge the record of 0050.

## Decision

- `POST /money/reviews/{requestId}/ask-again` and `.../resolve` take `reasonCode`, one of `SYSTEM_FAULT`, `CONFIRMED_WITH_THE_OTHER_SIDE`, `CUSTOMER_REQUEST` and `OTHER`, next to `reason`, and an optional `reference`. An action without a known code answers 400 `REVIEW_REASON_CODE_UNKNOWN`.
- `review_action` of money-service gets the columns `reason_code` and `reference` and a trigger that refuses updates and deletes. The three services keep the same record.
- The columns are added without NOT NULL, so the release before this one runs on the schema. A row written before this change has no code.

## What we gave up

- A caller that sent only a reason is refused. The endpoints were not released.
- The owner of the database can still drop the trigger.

## When to decide again

- With [#34](https://github.com/chrysaor/jaypay-rs/issues/34): a second person who approves.

## Links

- [#208](https://github.com/chrysaor/jaypay-rs/issues/208)
- [0049](archive/0001-0050/0049-an-operator-settles-a-recharge-that-needs-review-with-a-reason-and-an-audit-row.md)
- [0050](archive/0001-0050/0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md)
