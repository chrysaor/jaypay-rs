# 0037. A service connects to a database outside the cluster over verified TLS

## Release

0.13.0 (unreleased)

## Status

accepted

## Context

Decision [0036](0036-the-databases-on-aws-run-on-aurora-serverless-v2-and-everything-runs-postgresql-18.md) puts the databases of the AWS environment on Aurora PostgreSQL 18. Aurora PostgreSQL 17 and later set `rds.force_ssl` to 1 by default and refuse a connection without TLS. The services were built with `sqlx` without a TLS feature, so no service could connect, [#171](https://github.com/chrysaor/jaypay-rs/issues/171).

## Options

- Set `rds.force_ssl` to 0 in a parameter group of the cluster and keep connecting without TLS.
- Build the services with TLS and connect with `sslmode=require`, which encrypts and does not check the certificate.
- Build the services with TLS and connect with `sslmode=verify-full` and the certificate authority of the database.

## Decision

The services are built with the `rustls` feature of `sqlx`, and an environment whose database is outside the cluster sets `sslmode=verify-full` and `sslrootcert` in `DATABASE_URL`.

- The default of AWS stays as it is, and the traffic between a node and the database is encrypted.
- `rustls` and `ring` were already in the build through the HTTP client, so the feature adds no library to the images.
- A URL without `sslmode` keeps its meaning, so the Compose stack and the local cluster, whose PostgreSQL has no certificate, did not change.
- A certificate that fails the check ends the start of a service at once. Before, the failure counted as a database that is not up yet and was tried again for the whole wait.

## What we gave up

- The PostgreSQL of the Compose stack and of the local cluster still takes connections without TLS, so those stacks do not prove the encrypted path. `libs/common/tests/database_tls.rs` proves it against a PostgreSQL that accepts only TLS.
- An environment has to bring the certificate authority of its database to every pod as a file.

## When to decide again

- When the local stacks get a PostgreSQL with a certificate.

## Links

- Issues [#171](https://github.com/chrysaor/jaypay-rs/issues/171), [#165](https://github.com/chrysaor/jaypay-rs/issues/165)
- Decisions [0036](0036-the-databases-on-aws-run-on-aurora-serverless-v2-and-everything-runs-postgresql-18.md)
- [Security with Amazon Aurora PostgreSQL](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/AuroraPostgreSQL.Security.html)
