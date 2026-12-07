# 0088. The reports of the settlement site read copies that a ClickHouse of their own makes from PostgreSQL

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

[#36](https://github.com/chrysaor/jaypay-rs/issues/36) asks that the settlement site answers the questions of settlement, sales, fees and payouts by merchant and day, the time from payment to settlement, the payables over time and the failed payments, from ClickHouse, and that ClickHouse reads the tables of payment-service and money-service from PostgreSQL. The owner decided on 2026-11-29 against Kafka for this. The issue asks for a PostgreSQL account for each database that may only `SELECT` what the site needs, with its password from the environment, for a named collection so that no query text holds the password, for copies that ClickHouse refreshes so that a heavy query does not load the database of a service, for the age of each copy on the site, for settlement tables the account of Grafana cannot read, and for a test that runs every view against the schema the migrations leave. The trial of 2026-11-29 found that granting the named collection to a user did not work, and left it to this issue.

The owner's rules for the product apply: PostgreSQL holds the truth about money and ClickHouse is a model for reading, a screen that shows a number from ClickHouse says as of when it is, and a copy that falls behind or stops is seen in a metric, an alert and on the screen.

## Options

The issue names one way, a refreshable materialized view that copies a table every minute through a named collection. The points below were not written in the issue, and the implementation of #36 chose them without a decision of the owner:

- Which ClickHouse holds the copies: the one that stores logs and traces, or a second one.
- Who queries ClickHouse: the browser through the gateway, or payment-service for the site.
- The numbers: the interval of a copy, the age after which a copy counts as behind, and the thresholds of the alerts.

After the implementation, the documentation of ClickHouse and of PeerDB was read on 2026-12-07 to compare the way the issue names with the other ways to bring PostgreSQL into ClickHouse. The pages are under Links. They were read through a tool that fetches a page and answers questions about it, so the statements below are what that tool reported of each page, not text copied by hand. No page failed to open.

| Way | What the documentation says | What it would ask of this stack |
| --- | --- | --- |
| A refreshable materialized view over a table of engine `PostgreSQL`, the way of the issue | A refresh runs the query again and replaces the result atomically. The page says incremental views scale much better and that a refreshable view is for a complete computation over the whole data. A `SELECT` on the engine runs as `COPY (SELECT ...) TO STDOUT` in a read-only transaction of PostgreSQL. Named collections are recommended for production. The page on moving data from PostgreSQL says that reading through the `postgresql` table function fits a batch by a known watermark such as a timestamp, or a migration once, that it can scale to tens of millions of rows, and that larger data should be read in several requests | A role with `SELECT`, nothing else in PostgreSQL. Each copy reads the whole table |
| The database engine `MaterializedPostgreSQL` | Marked experimental, enabled with `enable_database_materialized_postgresql`, not supported in ClickHouse Cloud, whose users the page sends to ClickPipes. Needs `wal_level = logical` and a primary key or a replica identity on each table. A change of schema is not replicated and a breaking one stops the table until it is attached again, and a failover of PostgreSQL can break the replication | An experimental setting, logical replication, and a role that creates publications and replication slots |
| Change data capture over logical replication, PeerDB on a server of one's own and ClickPipes in ClickHouse Cloud | The page on moving data from PostgreSQL names both for replication. PeerDB needs `wal_level = logical`, a user with `REPLICATION`, a publication, and a primary key or `REPLICA IDENTITY FULL` on each table. The FAQ of ClickPipes says the changes wait in the replication slot while the pipe is paused or slow, so the slot grows, and recommends `max_slot_wal_keep_size` of at least 200 GB | Logical replication on PostgreSQL, a workload that runs the pipe, and a watch on the size of the slot, because a slot nobody reads fills the disk of PostgreSQL |
| An outbox or Kafka, read by the `Kafka` table engine and a materialized view | The engine delivers at least once, and a materialized view moves each batch of the topic into a `MergeTree` table | An event for every change of a row and a table that removes the duplicates. The owner decided against Kafka for this on 2026-11-29 |

## Decision

- A workload `settlement-clickhouse` holds the copies, in Compose and as a release of the dependency chart in `local`, `dev` and `prod`. It runs the image of `clickhouse` with its own configuration, `infra/docker/settlement-clickhouse`. Chosen by the implementation: on Kubernetes the ClickHouse of logs and traces is in the namespace `platform` and shared by the environments, while each environment has a PostgreSQL of its own, and a server of its own has no account of Grafana or of the Collector at all.
- payment-service migration `0030` creates the role `clickhouse_payment` and grants it `SELECT` on eleven columns of `payment` and six of `payout`. money-service migration `0020` creates `clickhouse_money` and grants it `SELECT` on `ledger_entry` and `ledger_line`. The paying member, the request id and the bank account number of a payout are not granted. A migration leaves the role without a login. `infra/docker/postgres/create-databases.sh`, which runs when PostgreSQL starts and in the Job `databases`, creates the roles when they are missing and sets their login and the password `SETTLEMENT_COPY_PASSWORD` each time.
- The configuration of `settlement-clickhouse` holds two named collections, `settlement_payment` and `settlement_money`, with the address from `SETTLEMENT_POSTGRES_ADDRESS` and the password from `SETTLEMENT_COPY_PASSWORD`. Its `startup_scripts` drop and create the databases `settlement_source` and `settlement` at every start: a table of engine `PostgreSQL` over each of `payment`, `payout`, `ledger_entry` and `ledger_line`, a `MergeTree` copy of each, a refreshable materialized view `copy_of_<table>` that replaces the copy every minute, and the views of the reports. The server runs the scripts without a user, so the materialized views read the named collections and no user is granted one. That answers the grant the trial could not make.
- The only user of the server is `settlement_site`, with the password `SETTLEMENT_READ_MODEL_PASSWORD`. It is read-only, may `SELECT` from the database `settlement` and from `system.view_refreshes`, cannot change a setting, and a query of it ends after 10 seconds or 10000 rows. It reads neither `settlement_source` nor a named collection. The users `default`, `otel` and `grafana` do not exist on this server.
- payment-service reads ClickHouse for the site over HTTP with `SETTLEMENT_READ_MODEL_URL` and `SETTLEMENT_READ_MODEL_PASSWORD`, both required. Chosen by the implementation, where the issue says the site queries ClickHouse: the routes are under `/settlement/reports/`, so the gateway and payment-service check the role and the group as for every other view, a member id is masked below the settlement manager as elsewhere, and the browser holds no password of ClickHouse. The values of a request reach ClickHouse as query parameters, never in the query text.
- The view `reports` of the settlement site opens from the settlement viewer in `finance`, `merchant-operations` and `risk`. Chosen by the implementation.
- `GET /settlement/reports/copies` answers each copy with `state`, `copiedAt`, `ageSeconds`, `lastTriedAt`, `nextTryAt`, `failure`, the message of the last refresh that failed, and `tookMilliseconds`, how long the last copy that succeeded took. A copy is `CURRENT`, `BEHIND` once it is older than 180 seconds, or `NEVER_COPIED`, whose age counts from the start of the server. Each report answers `copiedAt`, `ageSeconds` and `state` of the oldest copy it reads, read before its rows, with the copies it read, and answers 503 `COPY_NOT_READY` while one of them was never copied and 503 `READ_MODEL_NOT_ANSWERING` when ClickHouse does not answer. A copy that is behind still answers, marked `BEHIND`. The page Reports shows the time and the age of every report and the state and the failure of every copy.
- payment-service reads the state of the copies every 15 seconds and serves `jaypay_settlement_read_model_answers`, 1 or 0, and `jaypay_settlement_copy_age_seconds` for each copy. `SettlementReadModelNotAnswering` fires when ClickHouse has not answered for 5 minutes, and `SettlementCopyBehind` when a copy has been older than 300 seconds for 5 minutes. The interval of 60 seconds is the one of the trial. 180 seconds, 300 seconds, 5 minutes, 15 seconds, the range of at most 366 days, 30 days when none is asked, and 1000 rows were chosen by the implementation.
- The way of the issue stays. The comparison above was made after the implementation and changes nothing in it: the tables of the local stack hold thousands of rows, and the other ways need logical replication, which this issue did not ask for. What the comparison adds is the point at which the way stops fitting and a signal for it. payment-service serves `jaypay_settlement_copy_duration_seconds` for each copy, the time its last copy that succeeded took, and `SettlementCopySlow` fires when a copy has taken more than 20 seconds of the 60 between two copies for 5 minutes. The page Reports shows the same time for each copy. The 20 seconds were chosen by the implementation, as a third of the interval.
- A day is a day in UTC. Chosen by the implementation.
- `tests/settlement_reports.rs` of payment-service runs the migrations of both services, starts the image of the stack with the configuration of the stack, and compares every report with a query on PostgreSQL. It fails when a view of the configuration is read by no report. It also holds the tests of the two accounts the issue asks for, and `tests/clickhouse_account.rs` of money-service the one of `clickhouse_money`.

## What we gave up

- A copy is the whole table, made again every minute. It grows with the tables, and nothing copies only what changed. Each copy is also a read of the whole table on the PostgreSQL of the service, every minute.
- The number of rows of a table is not measured. The time of a copy is, and it stands for the size.
- The four copies are made at different moments, so a report over two of them, such as the sales and the payouts, can show a payment of one minute without its payout. Each report names the copies it read and the time of the oldest.
- A restart of `settlement-clickhouse` empties the copies, and the reports answer 503 until the first refresh, a few seconds.
- The network policy opens payment-service to `settlement-clickhouse` besides `settlement-clickhouse` to PostgreSQL, where the issue names only the second.
- One password, `SETTLEMENT_COPY_PASSWORD`, belongs to both PostgreSQL roles.
- `clickhouse_money` reads every line of the ledger, the lines of the wallets of members too, because PostgreSQL grants columns and not rows.
- A migration that renames or drops a granted column makes the copy fail from then on. The test fails in the same PR, and on a running stack the copy keeps its last rows, shows the failure and raises `SettlementCopyBehind`. The previous release of payment-service does not read ClickHouse, so it runs on the schema this one leaves.
- The connection from ClickHouse to PostgreSQL is not encrypted, and it was not tried against a PostgreSQL outside the cluster that requires TLS.
- The memory limit of 768 MiB comes from one measurement, 169 MiB idle with 20000 rows. It was not run on Kubernetes.

## When to decide again

- When `SettlementCopySlow` fires, or before a table passes about ten million rows, whichever comes first. The ten million are chosen by the implementation, below the tens of millions of rows the documentation of ClickHouse gives for one read through PostgreSQL. The change is then to copy only what changed: change data capture over logical replication, with PeerDB on a server of one's own or ClickPipes in ClickHouse Cloud, into a table that keeps the last version of a row. It asks for `wal_level = logical`, a role with `REPLICATION`, a publication and a watch on the replication slot. `MaterializedPostgreSQL` is not the change to make while it is experimental. A copy by a watermark is only possible for a table in which every change of a row moves a column, which this issue did not check for `payment` and `payout`.
- When the owner wants one ClickHouse for telemetry and settlement, or the browser to query ClickHouse itself.
- When PostgreSQL moves outside the cluster and requires TLS.

## Links

- [#36](https://github.com/chrysaor/jaypay-rs/issues/36)
- [#35](https://github.com/chrysaor/jaypay-rs/issues/35)
- [0075](0075-settlement-runs-on-a-site-of-its-own-whose-views-open-by-role-and-group.md)
- ClickHouse, [Refreshable materialized view](https://clickhouse.com/docs/materialized-view/refreshable-materialized-view), opened 2026-12-07
- ClickHouse, [PostgreSQL table engine](https://clickhouse.com/docs/engines/table-engines/integrations/postgresql), opened 2026-12-07
- ClickHouse, [MaterializedPostgreSQL](https://clickhouse.com/docs/engines/database-engines/materialized-postgresql), opened 2026-12-07
- ClickHouse, [Inserting data from PostgreSQL](https://clickhouse.com/docs/integrations/postgresql/inserting-data), opened 2026-12-07
- ClickHouse, [ClickPipes for Postgres FAQ](https://clickhouse.com/docs/integrations/clickpipes/postgres/faq), opened 2026-12-07
- ClickHouse, [Kafka table engine](https://clickhouse.com/docs/integrations/kafka/kafka-table-engine), opened 2026-12-07
- PeerDB, [Generic PostgreSQL source](https://docs.peerdb.io/connect/postgres/generic_postgres), opened 2026-12-07
