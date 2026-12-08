# 0104. A top-up without an address waits in a table of money-query-service

## Release

0.16.0 (unreleased)

## Status

accepted

## Context

money-query-service adds each top-up to the total of the address of its member, which it reads from membership-service. When membership-service did not answer for 15 seconds, or the member did not exist or had no address, the service logged a line and left the top-up out, decision [0014](archive/0001-0050/0014-money-query-service-counts-region-totals-in-postgres-from-zero.md). Nothing kept the top-up, counted it or added it later, so a total stayed wrong with no record of why.

[#415](https://github.com/chrysaor/jaypay-rs/issues/415) asks that such a top-up is kept, tried again until it is added or a person closes it with a reason, counted, listed and alerted on, and asks whether it is a case of [#221](https://github.com/chrysaor/jaypay-rs/issues/221), which parks a record a reader cannot process.

## Decision

- The top-up is written to the table `recharge_waiting_for_address` of money-query-service with the reason, and the reader goes on to the next record. It is not a case of #221: the record was read and is whole, and what is missing is an answer of another service, so the row holds the fields of the top-up and not the bytes of a Kafka record.
- A worker asks membership-service again for each row that waits: after 30 seconds, then twice as long each time, at most 1 hour. A top-up is added to the totals in the transaction that marks its row as added.
- A row is never deleted. A row that was added or closed refuses the same message for good, also after the inbox forgot it.
- A staff member closes a row through `POST /money/query/recharges-waiting-for-address/{messageId}/close` with a reason code and a note, which the row keeps with the name. A closed top-up is never added.
- `GET /money/query/recharges-waiting-for-address` lists the rows that wait, the gauge `jaypay_recharges_waiting_for_address` counts them, and the alert `RechargeWaitsForAddress` fires after 15 minutes above 0.
- The answer of the total keeps its shape, a number. The list says how many top-ups it leaves out.

## What we gave up

- A top-up of a member that never gets an address is asked for every hour until a person closes it.
- The total does not say by itself that it is incomplete. A caller reads the list for that.
- A member that changes address after a top-up waited has the top-up counted at the new address.
