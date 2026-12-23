# The stopped merchants ignored the page after the handover

## What happened

Once money-service decided the payouts, `GET /settlement/payout-stop/merchants` answered every open block of one merchant, the oldest first, whatever `size` and `before` asked. The settlement site asked for the 50 newest and showed all of them in the wrong order. No stop was missing and no payout was affected. We found it by reading the code for [#748](https://github.com/chrysaor/jaypay-rs/issues/748) and have no report of it from a deployed environment.

## Cause

The handler asked who decides the payouts before it read the page of the request. The path of money-service returned from there with the blocks as they came and `nextBefore` null, and the page was read only on the path of before the handover.

## Fix

The handler reads and checks the page first, for both paths. The blocks of money-service are sorted by `blockId`, the newest first, and cut to the page.

## Why the checks missed it

The test of the paging ran before the handover only. The test of the list after it asked for a page of 50 with three stops, compared it with the list without a page and sorted the merchants before it compared them, so it accepted any order and never asked for a second page.

## What changed so it is caught next time

The test of the list after the handover runs the same check as the other lists of the settlement site: the order, a page of 2 and the one after it, and four pages that are refused.

## What an operator does with a cluster that ran the code

Nothing. The list only reads, and it answers in pages after the upgrade.
