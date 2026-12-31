# Unmeasured backend tests piled up in one share

## What happened

On [a run of #1180](https://github.com/chrysaor/jaypay-rs/actions/runs/52815553983/job/163488081676), the first money-service job took 35 minutes and 28 seconds. The other three finished within 20 minutes. Four new binaries landed in the first share. One of them, `payout_batches`, took 1,080 seconds alongside 475 seconds for `bank_balance`.

## Cause

Placing an unmeasured binary changed the number of binaries in the share but left its measured time unchanged. A share with a shorter time than all the others stayed first for every new binary.

## Fix

Keep the longest measured binaries first. List the shares by increasing load once and distribute the unmeasured binaries in rounds. Refresh each duration with the middle value from the [first](https://github.com/chrysaor/jaypay-rs/actions/runs/52855688019), [second](https://github.com/chrysaor/jaypay-rs/actions/runs/52862733193) and [third](https://github.com/chrysaor/jaypay-rs/actions/runs/52868528873) successful runs sampled on main.

Replaying the same binary times reduced the largest sum in a money-service share from 1,995 to 1,090 seconds, 1,978 to 1,112 and 1,387 to 998. These sums exclude compilation, unit tests, documentation tests, runner delays and cache transfers. A long binary still sets a lower bound on the slowest share.

## Why the checks missed it

The test added one unmeasured binary. That first assignment was correct.

## What changed so it is caught next time

A regression adds five unmeasured binaries across four unequal shares, repeats the assignment and checks the full list of test arguments for every share.
