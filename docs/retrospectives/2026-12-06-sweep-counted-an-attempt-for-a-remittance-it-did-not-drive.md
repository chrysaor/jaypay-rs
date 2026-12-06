# The sweep of remittances counted an attempt for a remittance it did not drive

## What happened

The sweep of remittance-service raised `sweep_attempts` of every due remittance in one `UPDATE` and then carried them on one after another. A process that stopped after the `UPDATE`, or a store failure while one remittance was carried on, left the remittances after it with a sweep counted and no call sent. Five such runs put a remittance on the Reviews page with 5 attempts although nothing was tried for it.

No money was wrong. An operator was asked earlier than needed, and the count in the list said more than was done. It was found on 2026-12-06 while the fail point tests of [#250](https://github.com/chrysaor/jaypay-rs/issues/250) were written.

## Cause

`sweep` in `backend/services/remittance-service/src/application.rs` asked the store for all due remittances at once. The store picked and counted them in one statement, which is what keeps two instances from picking the same remittance in one wait, and committed it. The loop over the result came after that commit and left on the first store failure with `?`. So the count belonged to the batch, and the work to each remittance.

## Fix

A run of the sweep takes one remittance at a time. The store picks and counts one due remittance with the same `UPDATE ... FOR UPDATE SKIP LOCKED`, limited to one row and without the remittances the run already picked, and the run carries that one on before it asks for the next. A store failure while a remittance is carried on is logged with the remittance id, the run goes on with the others, and it answers the failure at its end.

The count is still committed before the first call of that sweep, so no call goes out uncounted. What is left: a process that dies between the count and the call uses one sweep of that one remittance without a call. `docs/services.md` names it under the known limitations.

## Why the checks missed it

Every test of the sweep held one unfinished remittance at a time or let every call succeed, and the two tests that stopped the sweep at its fail points checked that the next sweep finishes the remittance, not what the dead one had counted. The property test of the orders of events checks money and final states, and a count that is too high breaks neither. No test made the store fail in the middle of a sweep.

## What changed so it is caught next time

`tests/failpoints.rs` stops a sweep of two remittances after it counted the first, and again in the first call for it, and checks that one remittance has one sweep counted and the other none. It read `[1, 1]` where `[0, 1]` was expected before the change. A second test lets a trigger of the database refuse the first status change of a sweep and checks that the other remittance is finished by the same sweep. It found both `DEBITED` before the change. `tests/persistence.rs` runs four sweeps at once over eight due remittances and checks that each was picked and counted once.

The sweep of payment-service had the same shape, `sweep` in `backend/services/payment-service/src/application.rs`. A change of its own fixes it the same way, under the same issue.

## What an operator does with a cluster that ran the code

Nothing has to be done. A remittance on the Reviews page may show more attempts than calls were sent for it. Trying it again from the page sends the call, as before.
