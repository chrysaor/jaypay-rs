# 0036. The databases on AWS run on Aurora Serverless v2, and everything runs PostgreSQL 18

## Release

0.13.0 (unreleased)

## Status

accepted

## Context

The first run on AWS was planned with PostgreSQL as a workload in the cluster, as the local stacks have it. The owner asked on 2026-12-04 whether Aurora could host the databases at its smallest size.

Aurora has no micro instance class. Its smallest form is Serverless v2, whose capacity scales down to 0 ACU and pauses when an instance has no connection. Aurora PostgreSQL offers major version 18 and no 19, while the tests, the Compose stack and the charts ran 19.0.

## Options

- PostgreSQL as a workload in the cluster on AWS as well.
- Amazon RDS for PostgreSQL on a `db.t4g.micro` instance.
- Aurora Serverless v2.

## Decision

The owner chose Aurora Serverless v2, because its capacity costs nothing while it is switched off, and the region Tokyo, `ap-northeast-1`. The owner then decided that everything runs PostgreSQL 18, the version Aurora offers.

- The tests, the Compose stack and the charts run PostgreSQL 18.4, so that they prove what Aurora runs. Every backend test passed on 18.4 on 2026-12-04, and `make smoke` passed on the data of the 19.0 stack after a dump and a restore.
- The Compose volume of PostgreSQL carries the major version in its name, because an image of one major version does not start on the data of another.
- [#165](https://github.com/chrysaor/jaypay-rs/issues/165) builds the Terraform module and the values of the AWS environment.

## What we gave up

- PostgreSQL 19. Nothing in the code needed it: `RETURNING old.*`, the newest feature in use, exists from 18.
- An instance pauses only without a connection, and every service keeps a pool open and polls, so the workloads have to be scaled to zero or the cluster stopped for the capacity to cost nothing. The storage and the backups cost money either way.
- Aurora follows a new major version of PostgreSQL months after its release, so the version of the stack follows Aurora from now on.

## When to decide again

- When Aurora offers PostgreSQL 19.
- When the first run on AWS shows what Aurora costs for this stack.

## Links

- Issues [#165](https://github.com/chrysaor/jaypay-rs/issues/165), [#166](https://github.com/chrysaor/jaypay-rs/issues/166)
- Decisions [0034](0034-state-is-event-sourced-on-a-store-of-our-own.md)
