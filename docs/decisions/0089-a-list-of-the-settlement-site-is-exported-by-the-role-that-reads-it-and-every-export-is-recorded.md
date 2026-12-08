# 0089. A list of the settlement site is exported by the role that reads it, and every export is recorded

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

#37 asks that every list of the settlement site exports all the rows its filter selects, not only the page shown, as CSV that the server streams, with a header, amounts as whole numbers, times as ISO 8601 in UTC and a file name that carries the view, the filter and the time. The role decides the columns as on the screen: a viewer exports totals, an operator rows with masked member ids, a manager whole rows. A cell that starts with `=`, `+`, `-` or `@` must not run as a formula, an export above a row limit is refused with the count and a hint to narrow the range, and every export is recorded with who, which view, which filter, how many rows and when, for a manager to read on the site.

The owner decided on 2026-11-30 that the site offers CSV and Excel, with the Excel library chosen after a comparison, that a download holds up to 50,000 rows and the export menu says so, that the menu shows "Email me the file" for more rows, switched off and out of the scope of #37, and that a masked member id reads `10••••42`.

The instructions for the step added that the record cannot be deleted, that what a role and its groups may not see does not leave through an export either, with the server judging as it does for the screen, that an account number leaves with its last four digits only, and that a large list must not use up the memory of the service.

Decision 0075 lets only a settlement manager act on the site, and its tests give every `GET` of a view the role of the view and every other method to the manager.

## Options

The issue and the owner named the formats, the limit and the mask. Whether an export is a read or an action was not written down, so it was judged in this step: #37 says that a viewer and an operator export, an export changes no money and no state, and 0075 gives a read the role of its view, so an export is a `GET` of the view of its list. The values the issue leaves open were chosen in this step and are marked below.

## Decision

- An export is `GET <list>/export` in the view of its list, so the gateway and payment-service open it to the role and the groups that read the list. The ten lists are the payouts of a status, the unpaid payments, the open mismatches of the merchant reconciliation, the changes of its schedule, the merchants whose payouts are stopped, the approval requests, the refunds of a state, the negative balances, the failed webhook deliveries and the export record.
- The columns are the fields of the answer of the list, built by the same code as the answer and masked by the same function, so an export cannot show a role more than the screen does. The column names are the JSON names. Chosen in this step.
- A payout leaves with `bankAccountLast4` in place of the account number.
- A download holds up to 50,000 rows. Above it the answer is 400 `EXPORT_TOO_LARGE` with the count, the limit and a message to narrow the filter. Each list is read up to one row more than the limit and then counted. The unpaid payments, whose reason is worked out after the read, are read in batches of 5,000 in the order of their ids, and the rows of the filter are kept up to the limit and counted to the end.
- payment-service writes a row to `settlement_export` before it sends the file, also for a refused export, and sends nothing when the row cannot be written. Triggers refuse an update, a delete and a truncate. A call that names no staff member is refused, because the record needs a name. Chosen in this step.
- The view `exports` shows the record to a settlement manager of any group. The groups were chosen in this step.
- The file is CSV in UTF-8 with a byte order mark and CRLF. A text cell that starts with `=`, `+`, `-`, `@`, a tab or a carriage return gets `'` in front, the defence the merchant console of 0078 uses. A number stays a number.
- The body leaves in frames of 500 lines from the rows held in memory, without a new dependency. The limit bounds the memory, not a cursor of the database. Chosen in this step.
- The export menu of each list says the limit and that the export is recorded, and shows "Email me the file" switched off.

## What we gave up

- Excel is not built. The owner chooses the library after a comparison, which this step did not make.
- A viewer exports the two lists it reads, the changes of the schedule and the stopped merchants. The site has no view of totals yet, so there are no totals to export.
- The lists carry no merchant name, so the test of a cell that starts with `=` plants it in the bank name of a payout and in the reason of a change.
- The screen of the payouts still shows the whole account number, as #35 built it. Only the export cuts it.
- The export of the unpaid payments, the mismatches, the stopped merchants and the negative balances does not refresh the gauges that the screens of these lists refresh, because it does not read the whole list.
- A file that was recorded and then failed on its way to the browser still counts as exported.

## When to decide again

- When the owner has chosen the Excel library.
- When the file by email is built for an export above the limit.
- When the site gets a view of totals, for the export of a viewer.
- When a list grows past what the service should hold in memory, for a cursor of the database.

## Links

- [#37](https://github.com/chrysaor/jaypay-rs/issues/37)
- [#35](https://github.com/chrysaor/jaypay-rs/issues/35)
- [0075](0075-settlement-runs-on-a-site-of-its-own-whose-views-open-by-role-and-group.md)
- [0078](0078-the-merchant-console-reads-its-statistics-from-the-query-of-its-summary.md)
