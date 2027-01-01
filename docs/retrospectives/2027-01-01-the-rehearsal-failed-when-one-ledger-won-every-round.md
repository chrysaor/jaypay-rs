# The rehearsal failed when one ledger won every round

## What happened

The rehearsal of the payouts in the Smoke workflow failed on `main` twice on 2027-01-01, on `be724e14` and on `beeca505`, with `instances of the ledger that decided no round after the lift: 1`. Every count about money was 0. The runs in between passed.

## Cause

The two instances of money-service each ask for the turn of the minute, and the one that asks first decides the round. Nothing shares the turns out. The rehearsal counted that both instances had decided one, but did nothing to make it so. One instance can win every turn of a run.

## Fix

Before it counts, the rehearsal looks for an instance that decided no round. If there is one, it waits for the next round, stops the instance that won and waits until the other decides, then starts the first again. The count stays as strict as it was.

## Why the checks missed it

The check passed in most runs, and nothing was written down about the first failure on `be724e14`. The second came right after a change of how a round is numbered and looked like its doing. It was the older failure that showed it was not.

## What changed so it is caught next time

`test_rehearsal.py` runs the step with an instance that loses every turn, with one that takes its turn by itself, with two that decided and with a ledger that decides nothing, which fails.
