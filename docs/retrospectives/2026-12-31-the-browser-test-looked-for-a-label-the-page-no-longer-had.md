# The browser test looked for a label the page no longer had

## What happened

Smoke failed on `main` at `ef057a56` and `69ce457a`. The first of the main flows waited 20 seconds for `Payouts go to` on the page where a merchant applies, and the six flows after it did not run. The page itself worked. Between the two failures another change was merged.

## Cause

[#1201](https://github.com/chrysaor/jaypay-rs/pull/1201) renamed that label to `Linked bank account`, because the payouts no longer simply go to that account. It changed the test of the component and not `frontend/e2e/support.ts`, which looks for the same words.

## Fix

The browser test looks for `Linked bank account`.

## Why the checks missed it

The browser tests need the running stack, so they run in Smoke, after the merge. No check of a PR reads the words they look for. The change was reviewed by its diff, and the diff does not show a file that should have changed.

## What changed so it is caught next time

[What else to run after a change](../../CONTRIBUTING.md#what-else-to-run-after-a-change) says to search `frontend/e2e` for words that a page loses, and to run Smoke on the branch when a page of the main flows changes. That is a step for whoever makes the change and not a check.
