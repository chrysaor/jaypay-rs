# 0248. One business time zone for every day the services count by

## Release

0.23.0 (unreleased)

## Status

open

## Context

Every instant is stored and answered in UTC, but a day needs a midnight. That midnight was written in the code by name for the day of the limit of a staff member who acts alone, the days of the fake bank and the evidence of a payout, and as a fixed offset of nine hours in the check of a statement in money-service and in banking-service. `BANKING_STATEMENT_TIME_ZONE` moved only the schedule of the statements. With another zone than one of UTC+9, banking-service would have asked for one day and refused each line of it as booked on another ([#796](https://github.com/chrysaor/jaypay-rs/issues/796)).

## Options

- Count the days in UTC. A day would then change at 09:00 in Tokyo, in the middle of the working day of the staff and of the bank.
- Give each service a setting of its own. money-service checks the statements of banking-service by the day of each line, so two values that differ stop the matching.
- Read one name in both services and let the gate compare the two values.

A day can be taken by PostgreSQL or in the code. The check of a statement is a rule of the domain, which has no database.

## Decision

- `BUSINESS_TIME_ZONE` is the one setting. It is `Asia/Tokyo` when it is not set. The owner decided the default on 2026-12-21.
- `jaypay-common` reads it into `BusinessZone`, a crate of its own without a database, so that the domain may use it. The domain takes the day of an instant from it, and each query gets its name as a parameter.
- A service does not start when the name is not an IANA zone, when PostgreSQL does not know it, or when the two see another midnight on a day of the year before or after the start. PostgreSQL reads `CET` as an abbreviation without daylight saving time, so its days in summer would begin an hour late.
- `BANKING_STATEMENT_TIME_ZONE` is gone. `make verify STEPS=env` fails when the two services differ in an environment.
- No data changes. `Asia/Seoul` and `Asia/Tokyo` have the same midnight, so instances of the release before count the same days during the rollout.

## What we gave up

The code carries the time zone database of `jiff` beside the one of PostgreSQL, and the two can differ for a while after a country changes its rules. It is compiled in, so that a day does not depend on the files of the image. An environment that already keeps statements cannot move to a zone with another midnight: the kept days would no longer match the instants of their lines.

## When to decide again

When a second bank or a second country needs days of its own, or when an environment with statements has to change its zone.

## Links

- [#796](https://github.com/chrysaor/jaypay-rs/issues/796)
- [#785](https://github.com/chrysaor/jaypay-rs/issues/785), the times on the screens
- [Services](../services.md)
