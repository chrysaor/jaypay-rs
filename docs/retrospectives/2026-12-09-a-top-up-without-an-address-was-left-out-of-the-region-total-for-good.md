# A top-up without an address was left out of the region total for good

## What happened

A review of the event flow read `backend/services/money-query-service/src/application.rs` and found that a top-up whose address membership-service did not give was logged and dropped. The total of the region stayed lower than the money its members topped up, and no table, counter or list said which top-ups were missing. Nobody had reported a wrong total: the stack had not run with membership-service away for longer than 15 seconds while top-ups arrived.

## Cause

The reader asked membership-service for the address of the member, asked again every 2 seconds for 15 seconds, and then returned `Ok` for the record, so the offset moved on. The same happened at once for a member that did not exist or had no address. The choice was written down as a limitation when the service was ported, decision 0014: waiting longer would hold every record behind, and the service had no place to put a record aside.

## Fix

The top-up is written to `recharge_waiting_for_address` with the reason, a worker asks again and adds it in the transaction that marks the row, a staff member can close a row with a reason, and a list, a gauge and the alert `RechargeWaitsForAddress` show what waits, decision [0104](../decisions/archive/0.16.0/0104-a-top-up-without-an-address-waits-in-a-table-of-money-query-service.md).

## Why the checks missed it

The tests asserted the loss. `a_recharge_membership_service_does_not_answer_for_in_time_is_left_out_and_the_next_recharges_are_counted` and the unit test `leaves_a_recharge_out_when_membership_service_does_not_answer_within_the_patience` passed because the total was 0. `docs/services.md` described the same behaviour, so the code, the tests and the document agreed with each other and with nothing a member or an operator needs.

## What changed so it is caught next time

- The tests now say what an operator needs: the top-up is listed while it waits, is in the total after membership-service answers, is counted once when its message comes again, and is never counted after a person closed it.
- Not done: the other readers were not searched for a record that is acknowledged without its effect. That search is [#236](https://github.com/chrysaor/jaypay-rs/issues/236), and [#221](https://github.com/chrysaor/jaypay-rs/issues/221) gives a reader a place for a record it cannot process.

## What an operator does with a cluster that ran the code

A top-up that was dropped before this release is not in `recharge_waiting_for_address`, and its record may be gone from Kafka. Search the logs of money-query-service for `A recharge is left out of the region total`: each line names the recharge id, the member and the amount. Compare the total of a region with `POST /money/aggregation/get-money-sum-by-address`, which sums the balances now. No environment has run the service with real members.
