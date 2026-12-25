# 0203. Payout reservations share a durable budget

## Release

0.22.0

## Status

accepted

## Context

Two replicas can read the same unused payout capacity before either records an attempt. A lost reply also leaves the caller unsure whether an attempt consumed capacity. [#731](https://github.com/chrysaor/jaypay-rs/issues/731), [#732](https://github.com/chrysaor/jaypay-rs/issues/732)

## Options

1. Keep a counter in each replica and check the payout before calling the bank.
2. Serialize budget checks in the ledger database and record the first attempt and its budget usage in one commit.

## Decision

On 2026-12-23 the owner accepted option 2 for the existing PostgreSQL test path only. The test owner supplies one current limit per scope. The KRW currency and merchant limits must agree on the control incarnation and verification round. A missing or zero limit prevents a reservation. The caller cannot choose the round.

A transaction-scoped currency lock serializes checks across replicas. Separate queries at READ COMMITTED see the preceding committed reservation. The shared payout control lock protects the gate check until commit. Match the recorded P1 obligation and project both scopes before inserting. The immutable reservation uniquely binds a payment and an attempt key. Only the first successful commit returns `Recorded`. An exact retry returns `InquireOnly` and a conflict is refused.

Only reservations in the current round and incarnation count against the current round. All reservations remain unresolved across rounds and incarnations.

## What we gave up

Currency-level serialization can make unrelated merchants wait. Limits begin empty. Tests exercise the reservation and its budget accounting. The legacy confirmation path does not share this serialization, and recording a reservation conveys no permission to send to the bank.

## When to decide again

Before connecting a sender, coordinate limit provisioning with the currency lock, bind the bank evidence and destination, serialize confirmation, and fence the old senders. Measure contention in [#734](https://github.com/chrysaor/jaypay-rs/issues/734).

## Links

- [#731](https://github.com/chrysaor/jaypay-rs/issues/731)
- [#732](https://github.com/chrysaor/jaypay-rs/issues/732)
- [Decision 0172](archive/0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md)
