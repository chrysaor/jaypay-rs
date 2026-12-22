# 0209. A pass over the top-ups goes on across instances, and a finding is cleared only when seen mended

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

The [check of the top-ups against the ledger](0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md) reads every top-up of wallet-service and the whole journal. Several instances of wallet-service run, any of them can stop in the middle, and a request to the ledger or a statement on the database ends after 10 seconds. A top-up that is not judged in one pass says nothing about a difference found before.

## Options

1. One instance runs a whole pass in one go and starts over when it stops. A pass writes the list of what differs anew.
2. A pass is a row that any instance goes on with, a step at a time under a lease. A finding is a row that stays open until a pass judges the same top-up and no longer finds it.

## Decision

Option 2. On 2026-12-23 the owner confirmed the hour between the starts of two passes, that a full check runs across several turns, and that the page of the findings with the action that accepts one comes in the next change.

- **One open pass.** A unique index allows one pass that has not ended. An instance takes its lease for 5 minutes, at least four times the longest step, and a pass starts an hour after the last one started.
- **A step is one transaction** that first checks the lease, then moves the place of the pass, its counts and its findings together. A step of an instance whose lease was taken writes nothing.
- **A failure** of the ledger halves the top-ups asked at once. A top-up the ledger fails for alone, while it answers about another, is kept as `NOT_COMPARED` and the pass goes on. A ledger that answers nothing leaves the pass open where it is.
- **A finding** is cleared in the transaction of the step that judged its top-up and no longer found its kind. An entry without a top-up is cleared when a pass ends that walked the whole journal, saw no watermark go back and did not see the entry, 1,000 findings a step so that the end fits the limit of a statement.
- **Nothing is stopped or mended**, and no action accepts a finding in this change. An operator reads the two tables with SQL.

## What we gave up

A difference is found up to an hour and the length of a pass after it appears, and a finding that nothing can mend keeps its critical alert until a later change adds an action that accepts it. The rows of the two tables are never deleted and the number of findings has no limit. The cost of a pass grows with the top-ups and with the whole journal.

## When to decide again

When a pass comes near the two hours of `WalletTopUpsNotCheckedAgainstTheLedger`, when the first finding appears that nothing can mend, or when measurements show that a pass slows the writes of top-ups.

## Links

- [#688](https://github.com/chrysaor/jaypay-rs/issues/688)
- [0208](0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md)
