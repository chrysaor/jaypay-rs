# 0012. money-service runs the top-up saga on the durably crates

## Release

0.10.0

## Status

superseded by [0061](../0051-0100/0061-a-deadline-of-a-top-up-fails-after-ten-attempts-and-a-person-acts-on-late-work.md) for the attempts of a deadline: it fails after 10 and a person runs it again. The saga on the durably crates and the rest stand

## Context

In the Java version 0.9.0, `POST /money/increase-eda` starts `MoneyRechargeSaga` on Axon Framework, which keeps the saga, its deadlines and its commands in Axon's tables and in Axon Server. A sweep every 30 seconds runs a deadline that an instance lost when it stopped. [#53](https://github.com/chrysaor/jaypay-rs/issues/53) moves money-service to Rust without Axon, so the saga needs another home. Decision [0008](0008-durably-crates-start-in-jaypay-rs.md) put the saga, written on `durably-saga`, and the scenarios of the `RechargeSaga*Test` classes into `backend/libs/recharge-saga`, which no service used. The saga must not exist twice, and the durably crates hold no JayPay type.

## Options

A design document named the options for where the tables of the durably crates go and for what happens to the row of a saga that ended. Only the two it recommended were recorded:

- A new migration of money-service creates the tables, and the first migration, the schema of Java 0.9.0, stays as it is.
- The row of a saga that ended stays in `durably_saga` as a record.

Where the saga lives was left to the PR, on the condition that it exists once and that no JayPay type goes into a durably crate.

## Decision

The saga moves from `backend/libs/recharge-saga` into money-service, as `backend/services/money-service/src/adapter/recharge.rs`, and the crate is deleted. Its scenarios are tests of money-service now, in `tests/recharge_saga.rs`, which drive the saga through `POST /money/increase-eda` against a stand-in for banking-service and membership-service.

The second migration of money-service, `0002_durably_saga_deadline_outbox.sql`, creates `durably_outbox`, `durably_inbox`, `durably_deadline` and `durably_saga` from the `MIGRATIONS` of the four crates, and a test checks that it is the same SQL. The first migration does not change. A saga that ended keeps its row in `durably_saga`, with `ended_at` set. The owner was shown the options in a design document that recommended this one, raised no objection, and had asked that a decision without an answer goes ahead with the recommended option.

The steps call the other services over HTTP, decision [0010](0010-saga-steps-call-other-services-over-http.md). Each call is a row of `durably_outbox` written in the transaction that moved the saga, and each instance runs four dispatchers that send them. A call that fails or gets no answer is sent again after 1 second, doubling up to 60 seconds, until the other service answers. The answer goes into the saga in a transaction of its own under the id of the outbox message, so an answer that two instances got for the same message moves the saga once. The deadlines are rows of `durably_deadline`, and a deadline that fails runs again after 1 second, doubling up to 30 seconds, without a limit. No sweep is left, because a deadline is a row that any instance runs once it is due.

## What we gave up

- The tables grow by one `durably_saga` row and one `durably_inbox` row for each answer of each top-up. Nothing deletes them.
- A deadline before the charge was sent ends the top-up as failed without a rollback, where the Java saga sent one at every deadline.
- A 4xx answer to the charge ends the top-up as a refused charge, and a 4xx answer to the rollback leaves the top-up `ROLLBACK_UNCONFIRMED` at once. The Java saga waited for the deadline and the rollback attempts.
- A call is sent again until the other service answers, also after the saga ended, and the saga then ignores the answer.
- A change to the `MIGRATIONS` of a durably crate needs a new migration of money-service. The test that compares them fails until it has one.

## When to decide again

When the durably crates are published, or when the rows of ended sagas need to be removed.

## Links

- Issue [#53](https://github.com/chrysaor/jaypay-rs/issues/53)
- Decision [0008](0008-durably-crates-start-in-jaypay-rs.md), whose `recharge-saga` crate this replaces
- `MoneyRechargeSaga` of [the Java version 0.9.0](https://github.com/chrysaor/JayPay/blob/v0.9.0/backend/services/money-service/src/main/java/com/jaypay/money/adapter/in/axon/MoneyRechargeSaga.java)
