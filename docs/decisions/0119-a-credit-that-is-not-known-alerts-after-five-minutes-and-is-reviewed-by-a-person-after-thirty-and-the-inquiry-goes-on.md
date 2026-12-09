# 0119. A credit that is not known alerts after five minutes and is reviewed by a person after thirty, and the inquiry goes on

## Release

0.17.0 (unreleased)

## Status

accepted

## Context

When the top-up saga leaves the ledger, [#360](https://github.com/chrysaor/jaypay-rs/issues/360), a call that credits the wallet can end without an answer, and the saga does not know whether the credit happened. The other flows hand a case to a person after `REVIEW_SECONDS`, 3600 by default. The review of the ledger plan of 2026-12-09 said that a deadline decides who is told and how often the ledger is asked, never whether the operation succeeded, and gave five minutes for an alert and thirty for the review queue as values to start from and to correct with fault tests.

## Options

- **One hour for both, like the other flows.** One number to remember. A customer whose bank account was charged sees no money in the wallet for an hour before anybody is told.
- **An alert at five minutes and the review at thirty.** People know early and act only after the automatic inquiry had time. Two more settings, and thresholds that differ between flows.
- **Set the values after the fault tests of the issue.** Values with a reason. Nothing to start with until the issue is done.

## Decision

The alert fires when the unknown credit is five minutes old and the case enters the review of an operator when it is thirty minutes old. Both are settings. The automatic inquiry under the same identity goes on after each. The two values are the start, and [#360](https://github.com/chrysaor/jaypay-rs/issues/360) corrects them with what its fault tests measure. The thresholds of the other flows do not change. The owner accepted this on 2026-12-09.

## What we gave up

- One threshold for every flow.

## When to decide again

When the fault tests of [#360](https://github.com/chrysaor/jaypay-rs/issues/360) are done.

## Links

- [#360](https://github.com/chrysaor/jaypay-rs/issues/360)
- [#291](https://github.com/chrysaor/jaypay-rs/issues/291)
