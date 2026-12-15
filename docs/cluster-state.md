# The state of the cluster that is not in git

Everything declared is in git, and Argo CD builds a cluster again from it. The data in the volumes of the cluster is not in git. This page has one row for each volume that a workload of `deploy/envs` gets, and answers five questions for it:

1. What is in it?
2. What is lost when it is lost, and who notices?
3. Can it be built again, and from what?
4. What protects it today?
5. Which issue closes the gap, when there is one?

The page was written by reading `deploy/envs`, `deploy/charts/dependency`, `infra/docker`, `infra/terraform/modules` and the code of the services on 2026-12-07 ([#339](https://github.com/chrysaor/jaypay-rs/issues/339)). No volume was deleted to see what happens. `make verify STEPS=docs` fails when a volume of `deploy/envs` has no row here, and when a row names a volume that `deploy/envs` does not give.

## The two kinds of volume

The `dependency` chart gives a workload two kinds of volume, and the column Volume names them:

- `data` is the volume claim of the StatefulSet, `data-<workload>-0`, of the size `storage`, `1Gi`. The templates of `postgres`, `kafka`, `clickhouse`, `prometheus` and `grafana` claim one. It stays when the pod is replaced. It goes with the cluster: `make k8s-down` deletes the kind cluster and every volume on its one node, and `make cluster-down` deletes the namespaces and every volume. The StorageClass `gp3` of `deploy/cluster/ebs-storage-class.yaml` has the reclaim policy `Delete`, so a deleted claim deletes its EBS volume. Nothing copies a `data` volume anywhere.
- `scratch` is one `emptyDir` for each path of the `scratch` list of the workload. It goes with the pod: a rollout, a deletion of the pod or its move to another node empties it.

`vault` and `keycloak` claim no `data` volume. Vault runs in its development mode and keeps everything in memory. Keycloak keeps its realms in the database `keycloak` of PostgreSQL, `KC_DB_URL` in `deploy/envs/<env>/dependency/keycloak.yaml`.

## Volumes

| Environment | Workload | Volume | What is in it | What is lost with it, and who notices | Built again from | Protected today by | Issue |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `local`, `dev`, `prod` | `postgres` | `data` | `/var/lib/postgresql`: the databases of `infra/docker/postgres/initdb.d/01-databases.sql`. `membership`, `banking`, `money`, `remittance`, `payment`, `money_aggregation`, `money_query`, `settlement`, `event_flow` and `wallet` hold every table of the services: the members with their sealed emails, the bank accounts, the wallets, the ledger, the sagas, the outbox, the remittances, the payments, the payouts, the refunds, the Kafka offsets and every audit row. `keycloak` holds the realms `customer`, `partner` and `staff` with every account and its password | Every member, balance, payment and audit row of the environment, and the account of every customer. No alert says so, because nothing compares the data with a copy. `postgres` creates the empty databases again when it starts, a service creates its schema again when it starts, and after that the environment answers as a new one. A customer who cannot sign in notices | The schemas, from the migrations of each service. The realms, their clients and roles and the staff accounts, from `infra/docker/keycloak/import` and the Secret `jaypay`. The rows of the services and the accounts of the customers: from nothing | Nothing | [#339](https://github.com/chrysaor/jaypay-rs/issues/339) |
| `local`, `dev`, `prod` | `postgres` | `scratch` | `/var/run/postgresql` and `/tmp`: the socket and the lock file of the running server and its temporary files | Nothing that outlives the server | The server writes them when it starts | Nothing, and it needs nothing | none |
| `local`, `dev`, `prod` | `kafka` | `data` | `/var/lib/kafka/data`: the log of the broker, with the records of `jaypay.flow.events`, `jaypay.wallet.recharged` and `jaypay.ledger.entries` and the metadata of the one-node cluster | The records that their reader had not read yet. A step of `jaypay.flow.events` is then missing on the Event flow page, which is best effort already. A record of `jaypay.wallet.recharged` that money-service published and money-query-service had not read is not counted in the totals of money-query-service, and the outbox does not send it again, because it was published. No alert of `infra/docker/prometheus/alerts.yml` names Kafka. Nobody notices until the totals are compared with the ledger | The broker starts on an empty log. A reader whose stored offset Kafka no longer holds starts again at the earliest record. The lost records: from nothing by themselves. What they said is still in `wallet_change` and the ledger of money-service and in the state tables of each service, see [message-guarantees.md](message-guarantees.md) | Nothing | [#339](https://github.com/chrysaor/jaypay-rs/issues/339) |
| `local`, `dev`, `prod` | `kafka` | `scratch` | `/etc/kafka/secrets`, `/mnt/shared/config`, `/opt/kafka/config`, `/opt/kafka/logs` and `/tmp`: the paths the image writes at its start besides its data, which Compose mounts as `tmpfs` | Nothing that outlives the broker | The image writes them when it starts | Nothing, and it needs nothing | none |
| `local`, `dev`, `prod` | `vault` | `scratch` | `/vault/file`, `/vault/logs` and `/home/vault`: paths the image writes. Vault runs in its development mode, so the key that seals the emails of the members, `dbkey` in the mount `kv-v1/data/encrypt`, the policy `membership-service` and its token are in memory and not in these paths | The key in Vault, at every restart of the pod. membership-service reads the key once when it starts, so a running one notices nothing, and one that starts waits up to 120 seconds for the key and then fails to start | `infra/docker/vault/encryption-key.sh`, the `postStart` hook, writes the key from `ENCRYPTION_KEY` of the Secret `jaypay` and the token from `VAULT_MEMBERSHIP_TOKEN` at every start, and the pod is ready only when both are there. So the key is as safe as that Secret, see [The Secret](#the-secret) | The Secret `jaypay` | none |
| `local`, `dev`, `prod` | `settlement-clickhouse` | `data` | `/var/lib/clickhouse`: the databases `settlement_source` and `settlement`, the copies that the reports of the settlement site read. The server drops and creates both at every start and copies the tables of payment-service and money-service from PostgreSQL every minute, decision [0088](decisions/archive/0051-0100/0088-the-reports-of-the-settlement-site-read-copies-that-a-clickhouse-of-their-own-makes-from-postgresql.md) | Nothing that PostgreSQL does not hold. The reports answer 503 until the server runs and name a copy `NEVER_COPIED` until its first copy ended. `SettlementReadModelNotAnswering` and `SettlementCopyBehind` tell the operator | PostgreSQL, by the next copy, within a minute of the start | Nothing, and it needs nothing: an empty volume and a full one start the same way | none |
| `local`, `dev`, `prod` | `settlement-clickhouse` | `scratch` | `/tmp`: temporary files of the server | Nothing that outlives the server | The server writes them when it runs | Nothing, and it needs nothing | none |
| `platform` | `alertmanager` | `data` | `/alertmanager`, `--storage.path`: the silences somebody set and the notification log, the record of which alert was already sent to which receiver | The silences, so a silenced alert is sent again. The notification log, so every alert that fires is sent once more to Slack and Discord at the loss. Whoever reads the channels notices | The routes and the receivers, from `infra/docker/alertmanager` in git. The firing alerts, from Prometheus at its next evaluation. The silences: from nothing | Nothing | [#339](https://github.com/chrysaor/jaypay-rs/issues/339) |
| `platform` | `alertmanager` | `scratch` | `/tmp`: temporary files | Nothing that outlives the pod | Alertmanager writes them when it runs | Nothing, and it needs nothing | none |
| `platform` | `clickhouse` | `data` | `/var/lib/clickhouse`: the database `otel` with the tables `otel_logs` and `otel_traces`, which the Collector writes for every environment and keeps for 72 hours, `ttl` in `infra/docker/otel-collector/config.yaml` | The logs and the traces of the last 72 hours of every environment. No alert names ClickHouse. Whoever opens the logs or the traces in Grafana finds them empty | The tables, by the Collector, `create_schema: true`. The lines and the spans: from nothing | Nothing | [#339](https://github.com/chrysaor/jaypay-rs/issues/339) |
| `platform` | `clickhouse` | `scratch` | `/tmp`: temporary files of the server | Nothing that outlives the server | The server writes them when it runs | Nothing, and it needs nothing | none |
| `platform` | `grafana` | `data` | `/var/lib/grafana`: the database of Grafana itself and the plugin `grafana-clickhouse-datasource` that `GF_PLUGINS_PREINSTALL_SYNC` installs. The data sources and the dashboards are not in it: they are files of `infra/docker/grafana` that the chart mounts | What somebody made by hand in Grafana, such as a user, a folder or a dashboard saved there. Whoever made it notices | The plugin, at the next start. The data sources and the dashboards, from `infra/docker/grafana` in git. The password of the administrator, from the Secret `jaypay`. What was made by hand: from nothing | Git, for everything the repository declares | none |
| `platform` | `grafana` | `scratch` | `/tmp`: temporary files | Nothing that outlives the pod | Grafana writes them when it runs | Nothing, and it needs nothing | none |
| `platform` | `prometheus` | `data` | `/prometheus`: the samples of the last 3 days, `--storage.tsdb.retention.time=3d`, of every environment in `scrapeNamespaces` | The history of the metrics of the last 3 days, so every graph starts again at the loss. The current values come back with the next scrape. Whoever opens a dashboard notices | The rules and the scrape configuration, from `infra/docker/prometheus` in git. The samples: from nothing | Nothing | [#339](https://github.com/chrysaor/jaypay-rs/issues/339) |
| `platform` | `otel-collector` | `scratch` | `/var/lib/otelcol`: the place of the `file_log` receivers in each log file of the node, kept by the extension `file_storage`. Compose keeps it in a named volume, decision [0024](decisions/archive/0001-0050/0024-the-collector-keeps-its-place-in-a-volume-in-compose.md), the cluster in an `emptyDir` | The places, at every restart of the pod. The receivers read with `start_at: beginning`, so a new pod reads the log files that are still on its node from their first line | Nothing builds the places again. The lines themselves are not lost | Nothing | none |

The Collector also mounts `/var/log/pods` of its node, read-only. Those files belong to the node and the kubelet, and the Collector writes none of them.

Every service and every site gets an `emptyDir` at `/tmp`, the only place it may write, and a site one more at `/etc/nginx/conf.d`, where the entrypoint of the image writes its configuration at the start. The run of `keycloak-config-cli` gets one at `/tmp`. None of them holds state.

## The Secret

The Secret `jaypay` of each namespace is not a volume and not in git, and one of its keys cannot be made again: `ENCRYPTION_KEY`. membership-service seals the email of every member with it, in `membership` and in `membership_change`. Without that value no sealed email can be read again, whatever happens to Vault, which only holds a copy of it in memory.

| Where the Secret comes from | What holds the value | What protects it today |
| --- | --- | --- |
| The local cluster, `make k8s-up` | `infra/docker/.env`, which `scripts/stack/init-env.py` writes once with random values and git ignores | Nothing but that one file. A new file has a new key |
| A cluster of `make cluster-up` without the directory `secrets` in its environment | The file that `K8S_SECRETS` names | Nothing but that one file |
| A cluster of `make cluster-up` with the directory `secrets` | AWS Secrets Manager, one secret for each environment, `infra/terraform/modules/secrets` | Secrets Manager. A deleted secret can be restored for 30 days unless `kept_after_destroy` is false |

## A database outside the cluster

An environment may keep its databases outside the cluster, with the release `databases` in place of `postgres`, see [deploy/README.md](../deploy/README.md#a-database-outside-the-cluster). No environment of `deploy/envs` does. Such an environment has no `data` volume of `postgres`, and the databases of the services and of Keycloak are in the Aurora cluster of `infra/terraform/modules/database`, which keeps automated backups for `backup_days`, 7 unless set, and unless `kept_after_destroy` is false refuses its deletion and takes a final snapshot.

## Outside the environments

The Valkey of the rate limit service, `deploy/envoy-gateway/local/valkey.yaml`, runs with `--save ""` and `--appendonly no` and keeps nothing on disk. A restart forgets the counts of the current windows.

## Gaps

A gap is a row that says "from nothing" and "Nothing". Each has the issue of this page until it gets one of its own.

| Gap | Issue |
| --- | --- |
| The `data` volume of `postgres` holds every row of the services and every customer account, and nothing copies it | [#339](https://github.com/chrysaor/jaypay-rs/issues/339) |
| The records of `jaypay.wallet.recharged` that were published and not read are lost with the `data` volume of `kafka`, and nothing sends them again or says that the totals of money-query-service miss them | [#339](https://github.com/chrysaor/jaypay-rs/issues/339) |
| The logs and the traces of the last 72 hours are lost with the `data` volume of `clickhouse` | [#339](https://github.com/chrysaor/jaypay-rs/issues/339) |
| The metrics of the last 3 days are lost with the `data` volume of `prometheus` | [#339](https://github.com/chrysaor/jaypay-rs/issues/339) |
| The silences of Alertmanager are lost with the `data` volume of `alertmanager`, and every firing alert is sent once more | [#339](https://github.com/chrysaor/jaypay-rs/issues/339) |
| `ENCRYPTION_KEY` exists in one file wherever the Secret `jaypay` is made from a file, and without it no sealed email can be read | [#339](https://github.com/chrysaor/jaypay-rs/issues/339) |
