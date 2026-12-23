# 0216. A place in the journal is given up for good, and an entry without a payment is asked for again

## Release

0.22.0 (unreleased)

## Status

proposed

## Context

[0215](0215-the-check-of-the-payments-reads-what-is-new-and-a-pass-speaks-only-for-what-it-read.md) compares a payment once. A debit that arrives after its `FAILED` payment agreed, and a debit that no payment has, are found only from the journal. The pass therefore walks the entries that are new since its last walk with [`GET /ledger/payment-entries`](../api-contract.md#get-ledgerpayment-entries), [#688](https://github.com/chrysaor/jaypay-rs/issues/688). Two things follow that 0215 does not say: what becomes of the place of the walk, and of the payments that agreed, when the ledger was restored, and what closes a finding whose entry names no payment.

## Options

After a 409 `LEDGER_WENT_BACK` or another `incarnation`:

1. Walk again from the first entry, and compare only the payments that a walked entry names.
2. Walk again from the first entry, and compare every payment again.

For an open finding of an entry that names no payment:

1. Clear it when a walk does not show the entry.
2. Ask the ledger for that entry again in every pass, and clear it only when a right page of its transaction no longer shows it.
3. Keep it open for ever.

## Decision

Option 2 of both.

- **The place** is the `until` a walk was told, and only once that walk reached it. The step that sees a 409 or another incarnation drops the place in its own transaction. No later step reads the dropped value, and the pass walks again from the first entry, once. It ends `INCOMPLETE`, because the ledger changed below it.
- **An incarnation that appears where there was none is another one.** The migration that made the control row is older than the ids of the transactions, so a ledger that can be walked has one. `null` says that the row is missing, and nobody can tell what else is. The price of being wrong is one more walk.
- **What agreed, agreed with the ledger of before.** With the place the pass also gives up `compared_to`, so it compares every payment again. A walk that began at the first entry sets it back too, once it ends. An entry of a payment the pass compares later then needs no second question.
- **While a walk from the start is refused as well**, as after a dump was loaded into another server, the payments are compared like before, every pass ends `INCOMPLETE` and its row says why. Payments have no walk in the order of the keys. [#899](https://github.com/chrysaor/jaypay-rs/issues/899) decides whether they get one.
- **An entry is asked for by its transaction**, with the same endpoint and the same rule that found it. A walk of new entries never shows an old one again, so its silence proves nothing. When the transaction posted more than a page, the pass follows `next` to its end, a page a step. It does not work out the place just before the key, because the ledger orders the keys as its database sorts text, and another order would clear a finding whose entry is there.
- **A walk that is told the same bound as the walk before is held back**, and its pass is `INCOMPLETE`, whatever it found. Each page uses a transaction id, so the bound of a quiet ledger moves, and only a transaction that was open at both walks, an hour apart, keeps it. One that is open for a single pass does not change its result.
- **Entries without a transaction id** are noted in the pass and do not hold its result. They are fixed in number and older than 0.21.0, and a `PASS` speaks for what the pass read, as 0215 says.

## What we gave up

After a restore the first pass reads everything, which takes as long as the first pass of all. A finding of an entry costs one question in every pass. One whose transaction the ledger did not reach again after a restore cannot be asked for, stays open and holds the passes `INCOMPLETE` until the ids pass it. A transaction that somebody leaves open on the server of the ledger keeps every pass from `PASS`, also when nothing is wrong.

## When to decide again

When a pass over all payments is built, [#899](https://github.com/chrysaor/jaypay-rs/issues/899), or after the first restore of the ledger that is rehearsed.

## Links

- [#688](https://github.com/chrysaor/jaypay-rs/issues/688)
- [#905](https://github.com/chrysaor/jaypay-rs/pull/905), the walk in money-service
- [0215](0215-the-check-of-the-payments-reads-what-is-new-and-a-pass-speaks-only-for-what-it-read.md)
