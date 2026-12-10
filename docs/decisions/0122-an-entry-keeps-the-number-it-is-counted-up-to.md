# 0122. An entry keeps the number it is counted up to

## Release

0.17.0 (unreleased)

## Status

accepted

## Context

Settlement reads `GET /ledger/merchants` of money-service with `upTo`, the last payment it settles, and the ledger counts an entry when the number in its key is at most `upTo`. The query took that number out of `entry_key` with a regular expression for every line of the ledger, and wrote all of them to a temporary file it read five times. On the ledger the load runs left, 342,724 entries and 714,385 lines, one read took 11.3 seconds, and the sum of the fees alone 1.2 seconds for 28,937 lines. payment-service gave up after its timeout and settlement paid nothing out in that run, [#451](https://github.com/chrysaor/jaypay-rs/issues/451). The read also held PostgreSQL back from removing dead rows, [#457](https://github.com/chrysaor/jaypay-rs/issues/457).

## Options

- **Keep the number in a column.** A stored generated column holds what the regular expression gives, once for each entry. The read compares a number and reads only the lines of the three account types it sums.
- **Answer from the balance row of the payables of a merchant.** That row is [#356](https://github.com/chrysaor/jaypay-rs/issues/356) and does not exist yet, and it holds the balance of now, not the balance up to a payment.
- **Read from a read model.** [#218](https://github.com/chrysaor/jaypay-rs/issues/218), not built yet.

## Decision

`ledger_entry.counted_up_to` is a stored generated column, money migration `0025`. `GET /ledger/merchants` joins the lines of `MERCHANT_PAYABLES`, `MERCHANT_RECEIVABLES` and `BANK_TRANSFER_CLEARING` with their entries and compares the column with `upTo`. The same read on the same ledger took 0.2 seconds and the sum of the fees 17 ms, with the same answer.

The column is on `ledger_entry` and not on `ledger_line`. With the column on `ledger_line`, the image of the Java service `v0.9.0` that kept running on the migrated database answered its next top-up with 500, and the test of the takeover failed three times of three. It passed with the column on `ledger_entry`.

## What we gave up

- The read still sums every line of a merchant, so it grows with the payments of the merchants. The balance row of [#356](https://github.com/chrysaor/jaypay-rs/issues/356) or the read model of [#218](https://github.com/chrysaor/jaypay-rs/issues/218) ends that.
- The migration writes `ledger_entry` again and holds it for that time, 5.7 seconds for 342,724 entries.
- The cause of the failure of the Java image with the column on `ledger_line` is not confirmed, because its logs were not read. The likely one: its driver adds `RETURNING *` to an insert that reads a generated key, and PostgreSQL refuses a prepared statement whose result gets a column, "cached plan must not change result type". `ledger_line` has a generated key and `ledger_entry` has none.

## When to decide again

When the payables of a merchant have a balance row, [#356](https://github.com/chrysaor/jaypay-rs/issues/356).

## Links

- [#451](https://github.com/chrysaor/jaypay-rs/issues/451)
- [#457](https://github.com/chrysaor/jaypay-rs/issues/457)
