# 0121. The comparison of the bank balance keeps its sums and reads what came since

## Release

0.17.0

## Status

accepted

## Context

money-service compares the `BANK` account of the ledger with the closing balance of each reconciled statement day, decision [0080](../0.15.0/0080-money-service-compares-the-bank-account-of-the-ledger-with-the-balance-of-the-bank.md). The query read every line of the ledger for each day. On a ledger of 282,466 entries one run was still active after 22 minutes, PostgreSQL removed no dead row of `outlast_outbox` while it ran, and the outbox drained 20 messages a second instead of about 300, [#457](https://github.com/chrysaor/jaypay-rs/issues/457). Nothing limited its time, and it went on after money-service was started again.

On a database with 400,000 entries, 100,000 of them of remittances, the query did not end in 60 seconds. The part that looks for the second entry of each remittance compared every remittance with every entry.

## Options

- **Keep the sums and add what came since.** The row of a compared day holds the sums of the `BANK` account up to a time, and the next comparison reads the lines recorded after it. The time of a comparison follows the lines of a few days and not the size of the ledger.
- **Read from a place that is not the database of the transactions.** A long read there holds nothing back. The read model of the ledger is [#159](https://github.com/chrysaor/jaypay-rs/issues/159) and [#218](https://github.com/chrysaor/jaypay-rs/issues/218) and does not exist yet.
- **Only repair the slow part of the query.** The query still reads every line of the `BANK` account for each day, so it grows with the ledger.

## Decision

A compared day keeps `summed_until` and the sums of the openings, the remittances, the payouts, the rest and the top-ups held, in `bank_balance_comparison`. `summed_until` is 2 days before the cut-off, the window in which work counts as in flight, so that a line recorded late within that window is still read by the next comparison. The next day reads the lines from the `summed_until` of the day before to its cut-off, through the new index on `ledger_entry (recorded_at)`. The top-ups held are the sum of the `-held` and `-released` entries, which is 0 for a top-up that was released. The lookups of a second entry go through the primary key of `ledger_entry`.

The comparison runs under a statement timeout of 30 seconds, `BALANCE_READS_THE_LEDGER_FOR_AT_MOST`. A comparison that fails or is stopped writes the day as `LEDGER_NOT_READ`, which counts in `jaypay_bank_balance_days_not_compared` and the alert `BankBalanceNotCompared`, and the next pass tries again. The advisory lock that lets one instance compare at a time stays.

On the same 400,000 entries the new query took 0.56 seconds for the first day, which reads everything, and 0.14 seconds for a day after it.

## What we gave up

- A line with a `recorded_at` more than 2 days before a cut-off that is written after that day was compared is in no sum. Every entry is written with `now()`, so this needs a transaction open for more than 2 days.
- The first comparison after this release reads the whole `BANK` account once.
- The release before does not know `LEDGER_NOT_READ` and answers the list of the comparisons with an error while a day has that outcome.
- The two new indexes are built in the migration and hold writes to `ledger_entry` and `wallet_change` while they are built.

## When to decide again

When the ledger has a read model, [#218](https://github.com/chrysaor/jaypay-rs/issues/218), or when an entry can be recorded with a time in the past.

## Links

- [#457](https://github.com/chrysaor/jaypay-rs/issues/457)
- [#450](https://github.com/chrysaor/jaypay-rs/issues/450)
- [#458](https://github.com/chrysaor/jaypay-rs/issues/458)
- Decision [0162](../0.20.0/0162-the-comparison-of-the-bank-balance-keeps-a-checkpoint-by-transaction-id-and-a-second-query-verifies-it.md) replaces `summed_until` and its 2 days with a checkpoint by transaction id, once the steps of [#679](https://github.com/chrysaor/jaypay-rs/issues/679) are merged
