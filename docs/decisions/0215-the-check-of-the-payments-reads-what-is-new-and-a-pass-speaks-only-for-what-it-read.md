# 0215. The check of the payments reads what is new, and a pass speaks only for what it read

## Release

0.22.0 (unreleased)

## Status

proposed

## Context

The reconciliation of a merchant compares totals, so it does not see two payments whose amounts are swapped in the ledger, a debit from the wrong payer, or a payment that failed although the wallet was debited. [#688](https://github.com/chrysaor/jaypay-rs/issues/688) asks for a comparison payment by payment. The [check of the top-ups](0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md) reads everything in every pass. The design of this check assumes 300 payments a second, about 25.9 million a day, and works out that one day of them already takes longer to read than the hour between two passes.

## Options

1. Every pass reads all payments, as the check of the top-ups does.
2. A pass reads the payments that are new since the last one and those that are still open or differ. A slow pass over all payments runs apart from it.

For a debit that an old release recorded without a command or an event: an exception by its age, or none.

## Decision

Option 2, and no exception.

- **What a pass reads.** The payments after the last id of the pass before, up to a ceiling, and every payment with an open row in `payment_ledger_finding`. The first pass that compares begins with the first payment there is, so none is left out without a word.
- **The ceiling waits 6 minutes.** A payment gets its id before its transaction commits, so the newest id says nothing about the lower ones. A transaction of the service ends after 5 minutes at the latest.
- **`PASS` speaks for the range in the row of the pass** and the payments it looked at again, at the moment it looked. It needs that the pass reached the end of its range and that it could compare every payment it read. A payment that is still open is counted apart and is no difference.
- **The two reads, the lease, the steps and the clearing of a finding** are those of [0208](0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md) and [0209](0209-a-pass-over-the-top-ups-goes-on-across-instances-and-a-finding-is-cleared-only-when-seen-mended.md). The code is copied: the place and the phases of the two passes differ, and moving reviewed code about money together with new logic is the greater risk. It is shared once the two have the same shape.
- **`DEBITED` needs four records.** The ledger says that a payment was debited only when the wallet change, the command, the entry and the event all exist and tell one payment. An exception for old records would hide one that is really missing.
- **A finding stops nothing.** Whether one stops the payouts of its merchant, and how often the pass over all payments runs, the owner decides in [#899](https://github.com/chrysaor/jaypay-rs/issues/899).

## What we gave up

A payment that agreed is not read again, so a record that is changed or lost later is found only by the totals and by the refusal of the payout. A difference is found up to about two hours after the payment. Every debit from before 0.18.0, which has no command, and from before 0.13.0, which has no event, is a finding although nothing is wrong with the money. The two checks hold about 300 lines twice. The [limitations](../limitations.md#payment-service) list what else a `PASS` does not say.

## When to decide again

When the pass over all payments is built, [#899](https://github.com/chrysaor/jaypay-rs/issues/899), or when the check of the top-ups reads only what is new too.

## Links

- [#688](https://github.com/chrysaor/jaypay-rs/issues/688)
- [#902](https://github.com/chrysaor/jaypay-rs/pull/902), the question to the ledger
- [#906](https://github.com/chrysaor/jaypay-rs/pull/906), the rules for one payment
