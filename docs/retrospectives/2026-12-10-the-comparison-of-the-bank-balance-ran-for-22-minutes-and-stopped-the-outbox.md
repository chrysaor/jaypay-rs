# The comparison of the bank balance ran for 22 minutes and stopped the outbox

## What happened

The load runs for [#450](https://github.com/chrysaor/jaypay-rs/issues/450) on a stack whose ledger held 282,466 entries completed 127 of 160 top-ups a second and 11 of 320. The same build followed 160 a second on empty volumes. `pg_stat_activity` showed the comparison of the bank balance active for more than 22 minutes, also after money-service was started again.

## Cause

The query of the comparison looked for the second entry of each remittance in a list of every entry of the ledger, so its time grew with the remittances times the entries. While it ran, PostgreSQL removed no dead row of `outlast_outbox`: `VACUUM` answered "136,260 are dead but not yet removable", one claim of an outbox row read 130,261 buffers in 90 ms, and the outbox drained 20 messages a second. After the query was ended by hand the same four senders drained about 300 a second. No statement timeout was set, and PostgreSQL does not notice that the client of a running query is gone.

## Fix

The comparison keeps its sums and reads the lines recorded since, runs under a statement timeout of 30 seconds, and a day it could not read is `LEDGER_NOT_READ` and is tried again, decision [0121](../decisions/archive/0.17.0/0121-the-comparison-of-the-bank-balance-keeps-its-sums-and-reads-what-came-since.md).

## Why the checks missed it

The tests of the comparison wrote at most a handful of entries. `make load` is run on empty volumes, as `docs/load.md` asks for a fair comparison of rates, so no run met a ledger that already held data. Nothing watched for a query or a transaction that stays open.

## What changed so it is caught next time

- A test compares a day on 100,000 entries under a limit of a millisecond and expects the day listed as not compared, then compared by the next pass.
- A test removes the lines a comparison already summed and expects the next day to agree, so a comparison that reads them again fails.
- Not done: no test fails when another query of a service grows with its table. The time limit for every query and the alert for the oldest open transaction and for dead rows of the queue tables are [#458](https://github.com/chrysaor/jaypay-rs/issues/458). The same kind of read for the merchants is [#451](https://github.com/chrysaor/jaypay-rs/issues/451).

## What an operator does with a cluster that ran the code

Look for the old query before the new release starts: `SELECT pid, now() - query_start FROM pg_stat_activity WHERE query LIKE 'WITH bank AS%'`. End it with `pg_terminate_backend(pid)`. The outbox then drains by itself.
