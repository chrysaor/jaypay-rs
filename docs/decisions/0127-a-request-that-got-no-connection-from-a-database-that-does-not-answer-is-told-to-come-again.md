# 0127. A request that got no connection from a database that does not answer is told to come again

## Release

0.17.0

## Status

accepted

## Context

Decision 0098 answers a request that got no connection within `DATABASE_POOL_WAIT_MS` with 503 `DATABASE_BUSY` only when every connection of the pool is open and none is idle, and leaves a request that failed because the database is down a 500. [#471](https://github.com/chrysaor/jaypay-rs/issues/471) names what that did: with PostgreSQL stopped for 5 seconds under 160 top-ups a second, the 64 requests money-service worked on were answered with 500 and the body `Internal Server Error`, in each of 6 runs. The pool had 4 of 10 connections in use. The answer has no code and no `Retry-After`, so a caller cannot tell whether it may send the request again, and the traffic generator, which sends a 503 again, did not. None of the 64 left a record, while about 880 requests refused with `SERVICE_BUSY` in the same seconds were completed by a later try.

## Options

1. Leave it a 500, as 0098 decided.
2. Answer 503 with a code of its own and `Retry-After`.
3. Answer 503 `DATABASE_BUSY` for both.

## Decision

Option 2. A request whose store failed with `PoolTimedOut` while the pool was not full is answered with 503, `{"error": "DATABASE_UNAVAILABLE"}` and `Retry-After: 1`. `database::noted` marks the request with one of two reasons, a full pool or a database that gave no connection, and the request layer of `libs/common` replaces a 5xx answer of a marked request, as it did for the full pool. The issue asks for a code of its own, so the two causes stay apart for a caller and for an operator who reads the answers.

A statement that fails on a connection the request had, such as a connection that is cut, stays a 500.

## What we gave up

- The 500 no longer tells a request that never reached the database from a fault of the service. The code tells them apart.
- A caller that sends the request again meets the same database. With `Retry-After: 1` and a database that is down for longer, each try waits `DATABASE_POOL_WAIT_MS` again and is refused again. No service sends a request again, and how often a caller should is not decided here.
- A request without a request id that is sent again is carried out again when an earlier statement of it was committed before the connection was not given. That is as it is for `DATABASE_BUSY`.
- Three tests that stopped the database to see the default error body of a service now see this answer in place of that body.

## When to decide again

- When a retry policy for callers is written: the number of tries and the wait belong there.
- When a database that is down for minutes shows callers that keep coming every second.

## Links

- [#471](https://github.com/chrysaor/jaypay-rs/issues/471)
- [0098](archive/0051-0100/0098-a-pool-of-ten-connections-per-service-and-a-wait-of-three-seconds.md)
- [0125](0125-a-service-works-on-64-requests-at-once-and-refuses-the-rest.md)
