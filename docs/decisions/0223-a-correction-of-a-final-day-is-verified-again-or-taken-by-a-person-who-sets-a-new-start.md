# 0223. A correction of a final day is verified again or taken by a person who sets a new start

## Release

0.22.0 (unreleased)

## Status

proposed

## Context

[0221](0221-the-matching-starts-at-a-compared-close-and-stops-at-the-first-day-it-cannot-verify.md) left two stops of the pass of [#687](https://github.com/chrysaor/jaypay-rs/issues/687) without a way out. `FINAL_DAY_CORRECTED` ended only when the list named the kept document again, and the bank can correct the day of the start while it is still watched. Nothing moved `START_NOT_THE_LEDGER` on. 0221 said a way out has to exist before the matching decides anything.

## Options

For who names the day of a new start:

1. A rule: the day before the corrected one, or the same day when the start itself was corrected.
2. The person.

For who may set it:

1. An admin only.
2. An operator too.

For where it is done:

1. The API and a runbook.
2. A page of the admin console.

For the first start:

1. A day the bank no longer corrects, with a wait of about six days on a new installation and a new reason `START_STILL_WATCHED`.
2. The newest compared day, as before.

## Decision

The owner chose the first option of each on 2026-12-24.

- The first start is the newest compared day in the list that lies more than `CASH_STATEMENT_WATCHED_DAYS` days before the newest day the bank names. Until there is one the pass says `START_STILL_WATCHED`.
- A corrected day before the watched days is verified again without a person when money-service pinned no day more than `CASH_STATEMENT_WATCHED_DAYS` days after it under the start in force. The rule counts pins, not time. Otherwise, and for the day of the start, a person takes it.
- An admin sets a new start with `POST /ledger/cash-reconciliation/start`, with a reason and a reference to the evidence. The rule names the day. No day is skipped, so what was matched is not touched.
- The same day is taken only when the corrected day is the first start, which has no day kept before it. A later start is a day that was pinned before. Taking its correction as the start left its old pin in force and its new lines untaken, and a test matched an entry against lines the items did not have. So a later start that is corrected goes a day back like any other day. This narrows the rule the owner chose and waits for the owner's confirmation.
- `cash_genesis` gets one row for each start, numbered by `generation`, and each pin names the start it was written under. No row is changed or deleted.
- A new start keeps the cut-off, the watermark and the place the walk of the ledger starts at. A recount of the day of the start that changes them is refused with 409 `START_BOUNDARY_MOVED`.
- A statement that does not open with the close before it is still not taken. When the bank never issues the later days again, the pass stays `CHAIN_NOT_VERIFIED`.

This replaces two sentences of 0221. "`cash_genesis` is written once" and, in the flow states, "The start is never changed" no longer hold: a start is still never changed, but a later one can be added and is then the one in force. "The day of the start, and a pinned day before the watched days, is final. When the list names another document for it, the pass stops with `FINAL_DAY_CORRECTED`" holds only for the day of the start and for a day after which later days were pinned. The rest of 0221 stands.

## What we gave up

- A new installation pins nothing for about six days with the default.
- The two cases without a way out stay in [limitations](../limitations.md): a bank that never issues the later days again, and a recount up to another place of the ledger.
- No page of the admin console shows the stop. An admin reads and sends the requests by the runbook.
- A correction of a day before the start in force is no longer read.

## When to decide again

When the matching takes the place of the daily comparison, which needs the page. When a recount is seen that moves the cut-off or the watermark of the day of the start. When a real bank is connected and leaves later days unissued after a correction.

## Links

- [#687](https://github.com/chrysaor/jaypay-rs/issues/687)
- [0221](0221-the-matching-starts-at-a-compared-close-and-stops-at-the-first-day-it-cannot-verify.md), [0222](0222-an-entry-is-matched-only-by-the-request-its-family-names-and-the-rest-stays-open.md), [0201](0201-cash-matching-checks-the-expected-bank-statements.md)
- [The runbook](../runbooks/cash-reconciliation-start.md)
