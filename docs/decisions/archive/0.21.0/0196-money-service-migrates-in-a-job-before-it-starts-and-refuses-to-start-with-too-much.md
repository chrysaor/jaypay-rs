# 0196. money-service migrates in a Job before it starts and refuses to start with too much

## Release

0.21.0

## Status

accepted

## Context

Decisions [0194](0194-money-service-signs-in-with-a-role-that-owns-nothing.md) and [0195](0195-the-grants-of-money-service-live-in-its-migrations-and-a-test-holds-their-list.md) made the roles of money-service and their grants, and nothing signed in with them: money-service still signed in as the administrator and applied its migrations when it started. The design of step E of [#679](https://github.com/chrysaor/jaypay-rs/issues/679), which the owner reviewed and decided on 2026-12-20, says where the migrations run, what the service checks when it starts and how the release before keeps running. The owner decided that the service refuses at start on both of its pools (Q7), that a migration missing, failed or of another checksum is refused and an unknown newer one allowed (Q6), and that the service gets no `pg_read_all_stats` (Q8).

## Options

Where the migrations run:

1. The service, at start, signed in as a role that may change the schema.
2. A step before the service, signed in as `money_migrator`, which the service waits for.

What the service checks when it starts:

1. Nothing: the manifest names the right user.
2. Who it is and whether the schema is the one it was built for, before it serves, with no switch to turn it off.

## Decision

- Option 2 for where. `money-service bootstrap`, as the administrator, and `money-service migrate`, as `money_migrator`, run once before the service: in Compose as the services `money-bootstrap` and `money-migrate`, and in a cluster as two Jobs of the chart `service` in sync waves before the Deployment. The name of each Job ends in a hash of its whole spec and `runGeneration`, so every change of what it runs with runs it again, and an operator runs it again by raising `runGeneration`.
- Option 2 for the check. On its pool and on the pool of the reconciliation money-service refuses to start when its role is a superuser or may create databases, roles, replicate or bypass row security, owns the database, the schema or an object of it, is a member of any role, may create in the schema or the database, or may update, delete or truncate the journal, and when a migration it was built with is not applied, failed or was applied with another checksum, or an unknown one is older than its newest.
- The Deployment reads `MONEY_DATABASE_PASSWORD` and no key of its Jobs, which the gate checks.
- The gate counts one connection for a Job and for a Compose service that runs once.

## What we gave up

- A release of money-service needs its Jobs to complete before it starts, and a failed Job stops the sync until an operator raises `runGeneration`.
- The check runs at start. A grant made by hand while the service runs is found at its next start.
- The administrator stays in the Secret, for the bootstrap and for the seven other services ([#19](https://github.com/chrysaor/jaypay-rs/issues/19)).

## When to decide again

- When the other services move to roles of their own, their migrations move to Jobs of the same chart.
