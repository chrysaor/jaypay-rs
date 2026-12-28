# 0292. Settlement verifies external PostgreSQL over TLS

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

Decision [0088](archive/0.15.0/0088-the-reports-of-the-settlement-site-read-copies-that-a-clickhouse-of-their-own-makes-from-postgresql.md) gives the settlement reports a read model in ClickHouse. Its two PostgreSQL collections read the payment and money databases. The external deployment needs the verified server identity required by [0037](archive/0.13.0/0037-a-service-connects-to-a-database-outside-the-cluster-over-verified-tls.md). An isolated trial with the pinned images showed that the existing collections could connect in plaintext when the server offered no TLS. The same trial showed that `verify-full` refused an unrelated CA, a host name mismatch and a server with TLS disabled.

## Decision

An external settlement reader takes one DNS name and port with a packaged CA. Both collections use `verify-full`. The chart puts the server XML, users XML and CA in one immutable ConfigMap whose name depends on those files and the address. An older Pod keeps the exact mounted inputs for its revision. The in-cluster address `postgres:5432` keeps the existing chart settings.

The offline Dev readiness check compares the rendered settlement reader with the database Job for the external address, CA and required copy password Secret reference. The Job continues to provision the read roles. The [deployment guide](../../deploy/README.md#settlement-reports-from-an-external-database) records the checks for bringing the reports back after a restart.

## Tradeoffs

Changing the address or CA replaces the Pod, and ClickHouse has to refresh its copies again. An older revision needs its own configuration on restart. If the object was pruned, restore the exact verified bundle. A revision without verified TLS cannot serve as a rollback for external PostgreSQL.

## When to decide again

Review before the first external rollout, with both role logins, the four refreshed copies and a payment-service report read verified in the approved environment. Check certificate rotation and restart with the selected rollback bundle.

## Links

- [#194](https://github.com/chrysaor/jaypay-rs/issues/194)
- [ClickHouse PostgreSQL table engine](https://clickhouse.com/docs/reference/engines/table-engines/integrations/postgresql)
