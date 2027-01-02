# A sum that stood still was confirmed each day

## What happened

The kept sum of the ledger is used for 48 hours after it was confirmed, and is then built again. On a large ledger the scheduled reading had no time left to compare the sum, so the sum did not move. Its daily seal still agreed and confirmed it for another 48 hours, every day, while what came in since it was written kept growing. No release had the code, and no answer depended on the sum.

## Cause

The 48 hours counted from the time of the seal. A seal checks what came in between the last sum it checked and the newest one. When the sum has not moved, that interval is empty and agrees with itself, so the seal proves nothing new.

The sum did not move because of a second fault. The check for half an entry before a move asked `NOT EXISTS`. PostgreSQL expects that to stop at the first row and chose the index by entry, over every line of the ledger. A healthy ledger has no such row, so it always read to the end.

A third statement could go the same way: after several readings of a large increment on one connection, PostgreSQL kept one plan for every increment.

## Fix

The 48 hours count from when the sum that the seal checked was written. A sum that does not move is given up in time, and the next whole reading builds a new one. The check counts the broken entries instead of asking whether one exists, and every statement over the sum is planned for its own values.

## Why the checks missed it

The tests let days pass without a seal, and with a seal after each move. None let days pass with seals and without a move. The plans of the statements depend on the size of the ledger, and the tests of steps 3 and 4 had a few entries. The measurement of step 5 found all three.

## What changed so it is caught next time

- `a_sum_that_is_sealed_each_day_and_does_not_move_is_given_up_after_48_hours`.
- `a_move_looks_for_half_an_entry_in_what_came_in_and_not_in_the_whole_ledger` counts the pages the check reads in a ledger of 100,000 lines.
- `no_statement_over_the_kept_sum_keeps_one_plan_for_every_increment` reads twelve increments on one connection and looks at the plans PostgreSQL kept.
