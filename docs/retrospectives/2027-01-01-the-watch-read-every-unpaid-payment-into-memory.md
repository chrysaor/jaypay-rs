# The watch of the unpaid payments read every one of them into memory

## What happened

payment-service reached its memory limit of 64 MiB without a single request once 56,452 paid payments waited for their payout. With 84,452 it had restarted eight times. The process that restarts also pays the merchants, so it may never get to the payouts that would make the number smaller.

## Cause

Every 30 seconds the watch read each unpaid payment with all its columns into one list, to count them by reason and find the oldest. A page of the unpaid payments in the admin console did the same and cut 50 of them out of the list. The reason of a payment comes from a rule in Rust, so the rows were brought to the rule. Nothing limited how many.

## Fix

A reason depends on eight values of a payment: seven yes or no questions and the hold. The database groups the unpaid payments by those values and answers the number and the oldest payment of each group. The same rule in Rust gives each group its reason, so the rule is not written a second time in SQL. A page asks for the payments whose values belong to the reason asked, after the mark and up to the limit, in the same snapshot as the counts.

On a shared machine, in a debug build, with 100,000 paid payments of which about 94,000 wait for a payout:

| | Before | After |
| --- | --- | --- |
| Heap of one round of the watch | 114 MiB | 46 KiB |
| One round of the watch | 1.9 to 2.3 s | 0.7 to 1.2 s |
| A page of every reason | 1.6 to 2.3 s | 0.8 to 1.1 s |
| A page of one reason | 1.4 to 2.2 s | 2.0 to 2.5 s |

Reading the rows one by one would bound the memory too, but it moves every row to the service and holds the connection as long as the old read did. Reading them in batches of 1,000 took about 10 s, and in batches of 5,000 about 3 s and 7 MiB.

## Why the checks missed it

The tests of the list and of the metrics had at most 51 unpaid payments and looked at the answer, not at what it took to get it.

## What changed so it is caught next time

`tests/unpaid_in_bounds.rs` adds up the rows that the statements of a round of the watch and of a page return, and fails above 300 with 6,000 payments. A second test compares every page of every reason and every metric with the same payments read one by one.
