# Local stack

`compose.yaml` runs every JayPay service, both web front ends, the infrastructure they need and the observability stack as one Compose project named `jaypay`. Every host port binds to `127.0.0.1`.

## Run it

From the repository root:

```sh
python3 scripts/stack/init-env.py
make images
docker compose -f infra/docker/compose.yaml up -d --wait
scripts/stack/smoke.sh
```

1. `scripts/stack/init-env.py` writes `infra/docker/.env` from `.env.example`. It replaces `<hex:N>` with N random bytes in hex and `<password:N>` with N random characters that pass the Keycloak password policy of the realm `staff`, keeps a lowercase prefix such as `admin-` in front of either, keeps values that are already set, and never prints them. Run it again after `.env.example` gains a key. When the file is missing but the volumes of the Compose project `jaypay` exist, it writes nothing and stops, because the databases in those volumes keep the passwords of the `.env` that created them. Copy `infra/docker/.env` from that checkout, as a new git worktree has none.
2. `make images` builds the service images, the front-end images, `jaypay/grafana` and `jaypay/gateway`. Compose builds the OpenTelemetry Collector image and the image of `compose-identity`, which issues the service tokens, on first start. See [service identity in Compose](../../docs/runbooks/compose-identity.md).
3. `up -d --wait` returns once every container reports healthy.
4. `scripts/stack/smoke.sh` checks that every service and job verifies its callers and that a service refuses a call without a token, a name without its proof and the token of the gateway under another name, signs a member up through the web site, registers a bank account, tops the wallet up twice through the saga, checks that a saga top-up of a member that membership-service does not know ends as failed and moves no money, checks that a viewer sees each of those top-ups and one the bank refuses as an event flow with every step and the step that failed, pays, checks that the payment stays `PAID` for the batch of its payout day while the merchant waits for its payout account, that no payout of one payment is sent and that banking-service refuses a transfer to a bank that remittance-service did not ask for, checks that the running realms hold the settings of their files in `keycloak/import` and no `${...}` placeholder, signs the three default staff accounts in to the admin console through the real Keycloak Authorization Code flow with PKCE, checks that a request without a staff token or with a customer token is refused, that the customer API refuses a token of the partner site's client, that each of the three sites sends its security headers, keeps its page out of the cache and answers 404 for an asset it does not have, that a viewer cannot write, that a merchant issues an API key on the customer site and no staff role creates one, that the key opens a checkout session which the member approves and the key then reads as paid, that a second key works before an operator revokes the first with a reason, and that the revoked key opens nothing while the second still reads, that a merchant an operator switched off keeps its paid payment out of the settlement list and is refused a new payment, and is paid at the fee rate the operator set once it is switched on again, that no payout stop is in force on a ledger that reconciles and only an admin may lift one, that the saga top-ups of the run's own region add up in the region total of money-query-service, that signing out ends the Keycloak session, that an account created through the Keycloak admin API is refused a weak password, signs in, and once disabled can neither sign in nor refresh, that five wrong passwords lock an account so that even the right password is refused, and then checks that every service shipped logs to ClickHouse, that the HTTP and Kafka traces cross services and the saga trace leads to its logs, that Prometheus scrapes every service, that an anonymous Grafana visitor cannot create a dashboard, folder, datasource or user and sees the alert rules `GatewayRateLimitFailedOpen`, `SettlementPayoutsStopped`, `LedgerDoesNotReconcile`, `LedgerEntryUnbalanced`, `LedgerNotReconciled` and `BankTransferNotConfirmed` of Prometheus, that Prometheus sends its alerts to Alertmanager and Grafana reads it, that the ClickHouse user `grafana` reads `otel` but cannot create, drop or insert, that the Vault token of membership-service reads its key but cannot write it, list mounts or create tokens, that the gateway serves each of the three sites from a new container within 10 seconds after it replaces the site containers, and that no container except the Collector, which reads the Docker log files, runs as root or publishes a port beyond `127.0.0.1`. It exits non-zero and prints the cause on the first failure, and then writes the logs of every container, through `scripts/stack/stack-logs.py` with the values of `.env` redacted, to `build/stack-logs/smoke-<UTC time>` of the repository, or to `SMOKE_LOGS_DIR`, before anything can take the stack down.

Stop the stack with `docker compose -f infra/docker/compose.yaml down`. Add `-v` to drop the named volumes as well.

`postgres/initdb.d/01-databases.sql` creates one database per service and the `keycloak` database when the `jaypay_postgres-18-data` volume is new. PostgreSQL runs that directory only on an empty volume, so `postgres/create-databases.sh` runs as the `post_start` hook of the container on every start, waits for the server and creates any database from `01-databases.sql` that the volume lacks. An existing volume therefore gains the `keycloak` database on the next `make up`. The PostgreSQL healthcheck connects to `keycloak`, so Keycloak starts only after that database exists. The `auth` database of earlier versions stays in an old volume unused.

## Resources

| Docker gets | What runs |
| --- | --- |
| 10 GiB of memory | The stack of `make up` |
| 16 GiB of memory | The stack, and the local cluster of `make k8s-up` or the backend tests, which start PostgreSQL and Kafka in containers |
| 6 CPUs, 16 GiB of memory and 100 GiB of disk | What JayPay is developed on, colima on Apple Silicon |

The 38 containers of the stack have memory limits that add up to 8,320 MiB, which `make verify STEPS=docs` counts again from `infra/docker/compose.yaml`. The first two rows are that sum with room for Docker and a build, and neither was measured on a machine of that size.

## Container privileges

Every container runs as a numeric non-root user, drops every Linux capability, sets `no-new-privileges` and, except Keycloak, has a read-only root file system. The one exception is `otel-collector`, which runs as `0:0` to read the Docker log files, with no capability, a read-only root file system, `/var/lib/docker/containers` mounted read-only and its own volume, see [docs/observability.md](../../docs/observability.md#the-collector-reads-the-stdout-of-a-rust-service). A container writes only to its named volume and to the `tmpfs` mounts that `compose.yaml` lists for it, which the local cluster mirrors as `emptyDir` volumes. `make verify` fails when a published port binds to another address than `127.0.0.1`, when a container lacks one of these settings, or when the cluster runs a container with another user, root file system or set of scratch paths than Compose. The Collector is the one container whose user may differ.

| Container | User | Read-only root | Written outside its volume |
| --- | --- | --- | --- |
| Services | 10001 | yes | `/tmp` |
| Web site, admin console | 101 (nginx) | yes | `/tmp`, `/etc/nginx/conf.d` for the `default.conf` the image renders from its template |
| PostgreSQL | 70 (postgres) | yes | `/var/run/postgresql`, `/tmp` |
| Keycloak | 1000 (keycloak) | no | Keycloak rebuilds its Quarkus application under `/opt/keycloak/lib` on every `start` that is not `--optimized`, and running optimized needs an image built for it |
| Kafka | 1000 (appuser) | yes | `/opt/kafka/config` and `/opt/kafka/logs`, which the entrypoint writes from the environment, `/etc/kafka/secrets`, `/mnt/shared/config`, `/tmp` |
| Kafka UI | 100 | yes | `/tmp` |
| Vault | 100 (vault) | yes | `/vault/file`, `/vault/logs`, `/home/vault` for the token the CLI keeps |
| ClickHouse | 101 (clickhouse) | yes | `/tmp`. The users come from `clickhouse/users.d/jaypay.xml`, so `CLICKHOUSE_SKIP_USER_SETUP` keeps the entrypoint from writing one |
| settlement-clickhouse | 101 (clickhouse) | yes | `/tmp`. The one user comes from `settlement-clickhouse/users.d/settlement.xml` |
| OpenTelemetry Collector | 0 (root) in Compose, 10001 with the group 0 in the cluster | yes | nothing. Its volume `otel-collector-state` is `/var/lib/otelcol`, where the `file_log` receiver keeps its place in each log file, an `emptyDir` in the cluster |
| Prometheus | 65534 (nobody) | yes | nothing |
| Alertmanager | 65534 (nobody) | yes | `/tmp`, for the configuration and the webhook address files that `alertmanager/start.sh` writes |
| Grafana | 472 (grafana) | yes | `/tmp` |
| compose-identity | 10001 | yes | nothing. Its volume `identity-state` keeps its signing key and certificate, and the volumes `identity-gateway` and `identity-<workload>` the tokens it writes for each |
| keycloak-config | 65534 (nobody) | yes | `/tmp`, for the JVM and the cache of the tool's script engine |

Vault dev mode cannot be hardened further: it keeps everything in memory, starts unsealed with the root token from `VAULT_TOKEN` and listens on plain HTTP. `vault/encryption-key.sh` writes `ENCRYPTION_KEY` and creates `VAULT_MEMBERSHIP_TOKEN` with a policy that reads only `kv-v1/data/encrypt/dbkey`, so membership-service never holds the root token. The ClickHouse user `otel` keeps full rights because the Collector creates its tables; the user `grafana` runs with `readonly = 2` and `SELECT` on `otel.*` only. Anonymous Grafana visitors are viewers, and Kafka UI runs with `KAFKA_CLUSTERS_0_READONLY`. Kafka has no authentication on its loopback port.

The volume of PostgreSQL carries the major version in its name, `jaypay_postgres-18-data`, because a PostgreSQL image does not start on the data of another major version. After a change of the major version the stack starts on a new, empty volume and the old one stays. To move the data, dump it with the old version and restore it into the new one before the services start:

```sh
make down
docker run -d --name jaypay-old-postgres -u 70:70 --tmpfs /var/run/postgresql:uid=70,gid=70 \
  -v jaypay_postgres-data:/var/lib/postgresql postgres:19.0-alpine3.24
docker exec jaypay-old-postgres pg_dumpall -U jaypay --clean --if-exists > all.sql
docker rm -f jaypay-old-postgres
(cd infra/docker && docker compose up -d --wait postgres)
docker exec -i jaypay-postgres-1 psql -U jaypay -d postgres -q < all.sql
make up
```

The restore reports two errors about the role `jaypay`, which exists already and is the current user. The dump holds every row of the stack, so delete `all.sql` afterwards. `docker volume rm jaypay_postgres-data` removes the old data once the new stack is checked.

membership-service encrypts member emails with AES-GCM and cannot read rows written by its earlier ECB-mode code, so looking those members up fails. If your `jaypay_postgres-18-data` volume holds such rows, run `docker volume rm jaypay_postgres-18-data` after `make down`.

## Addresses

| What | Address |
| --- | --- |
| Web site | http://localhost:8090 |
| Admin console, staff sign-in | http://localhost:8091 |
| Keycloak admin console, user `admin` with `KEYCLOAK_ADMIN_PASSWORD` | http://localhost:8092 |
| Demo shop, takes a payment after `make shop-key` | http://localhost:8098 |
| Developer site | http://localhost:8099 |
| Grafana, view without a login | http://localhost:3030 |
| Prometheus | http://localhost:9090 |
| Alertmanager | http://localhost:9093 |
| Kafka UI | http://localhost:8989 |
| ClickHouse HTTP, user `otel` | http://localhost:8123 |
| Vault, dev mode | http://localhost:8200 |
| PostgreSQL, user `jaypay` | localhost:5432 |
| Kafka | localhost:9092 |
| OTLP gRPC and HTTP | localhost:4317, localhost:4318 |
| Services | none: the sites reach them through the gateway, and the smoke test from a curl container in the Compose network that sends a token of the gateway, see [calling a service directly](../../docs/runbooks/compose-identity.md#call-a-service-directly) |

The sites use 8090, 8091, 8094, 8097, 8098 and 8099 because 3000 and 3001 are common development server ports. All six are ports of the `gateway` container, Envoy Gateway in its standalone mode. On 8090 it serves the customer site from `frontend-web`, passes `/realms/customer/` and `/resources/` to Keycloak for the sign-in pages, and forwards the `/api/<service>/` requests of its screens when the customer token is valid, and the sign-up without one. On 8091 it serves the admin console from `frontend-admin`, passes `/realms/staff/` and `/resources/` to Keycloak for the sign-in pages, and forwards an `/api/<service>/` request only when its staff token carries the role of the route. On 8094 it serves the partner test site from `frontend-partner` and passes `/realms/partner/` and `/resources/` to Keycloak. On 8097 it serves the settlement site from `frontend-settlement`, passes `/realms/staff/` and `/resources/` to Keycloak, and forwards an `/api/payment/` request only when the role and one of the groups of its staff token open the view of the route. On 8098 it serves the demo shop from `frontend-shop` and forwards `/api/` to `shop-server`, and on 8099 it serves the developer site from `frontend-developers`. Neither of the two has a sign-in or reaches a JayPay service. Its routes are `gateway/config/gateway.yaml`, which `make gateway-config` renders from the chart `deploy/charts/gateway` with `gateway/values.yaml`, so Compose and the cluster run the same routes. `make images` builds `jaypay/gateway` from the Envoy Gateway image and the Envoy binary of the matching Envoy image, because the standalone mode would otherwise download Envoy when it starts. The image also holds busybox, only for its `HEALTHCHECK`, which asks Envoy's readiness listener on port 19003 inside the container. `gateway-certificates` runs once before the gateway and writes the certificates between the controller and Envoy into the volume `gateway-state`. The gateway has no rate limit in Compose.

## Staff accounts

Keycloak keeps the staff accounts in the realm `staff`, which `keycloak/import/staff.json` defines with its roles, the groups `finance`, `merchant-operations` and `risk`, the clients `jaypay-admin-console` and `jaypay-settlement-site` and one account per role. The file holds no password: `${STAFF_ADMIN_USERNAME}`, `${STAFF_ADMIN_PASSWORD}` and the other `STAFF_*` placeholders are replaced with the environment of the container that reads the file. [Realm files](#realm-files) says how a change to the file reaches a running Keycloak. The password of a default account is set only when the account is created, so a password changed later stays.

Sign in to http://localhost:8091 with the `STAFF_*` values. Manage accounts, roles and passwords in the Keycloak admin console at http://localhost:8092 as `admin` with `KEYCLOAK_ADMIN_PASSWORD`, in the realm `staff`. It replaced the staff accounts page of the admin console. A role includes everything the role below it can do.

| Realm role | Can |
| --- | --- |
| viewer | Read every screen of the admin console |
| operator | Also edit members and mark payments settled |
| admin | Everything an operator can do |
| settlement-viewer | Open the views of the settlement site that the groups of the account see, from the reconciliation schedule and the payout stop |
| settlement-operator | Also read the payouts, the unpaid payments and the mismatches, with member ids masked |
| settlement-manager | Also see member ids and act on payouts, payments, the reconciliation and the payout stop |
| settlement-admin | Also read the payout authority with `GET /settlement/payout-authority` and adopt an incarnation of the payout control with `POST /settlement/payout-authority/adoption`. No account holds it: an admin of the realm gives it to a person who has to read it or to adopt one |

The roles of the admin console open nothing on the settlement site, and the settlement roles open nothing on the admin console. Sign in to http://localhost:8097 with the `STAFF_SETTLEMENT_*` values: the default settlement viewer and manager are in the group `finance` and the default settlement operator in `merchant-operations`. A view opens to a group as [docs/services.md](../../docs/services.md#gateway) lists.

The password policy asks for 12 to 128 characters, an uppercase letter, a lowercase letter, a digit and a symbol, not the username or email, not one of the last 5 passwords, and not a password from `keycloak/password-blacklists/common-passwords.txt`. Keycloak keeps that list in a Bloom filter sized by the line count of the file, so the file ends in empty lines up to 10,000 lines, and the filter refuses about 1 in a billion passwords that are not in the list. With only its entries it refused about 1 in 1700. Add a password above the empty lines, and `make verify` fails when the file has fewer than 10,000 lines. Five wrong passwords lock an account for a minute, longer with each further failure up to 15 minutes, and two failures within a second lock it at once. Staff change their own password and add an authenticator app at http://localhost:8091/realms/staff/account. The app is optional. An access token lasts 2 minutes and the console refreshes it, and a session ends after 30 idle minutes or 8 hours.

Keycloak runs `start` with `KC_HTTP_ENABLED`, because the local stack has no TLS. `KC_HOSTNAME` is the admin site's URL, so every token carries the issuer `http://localhost:8091/realms/staff`, which the gateway expects. [docs/system-reference.md](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/architecture.md#one-origin-for-the-browser-and-the-containers) explains why.

## Customer accounts

Keycloak keeps the customer accounts in the realm `customer`, which `keycloak/import/customer.json` defines. A sign-up on http://localhost:8090 creates the account: membership-service calls the Admin API with the client `jaypay-membership-service` and `CUSTOMER_ACCOUNTS_CLIENT_SECRET`. The username is the email address, and the password follows the policy of the staff realm.

The realm's `frontendUrl` is http://localhost:8090, so its sign-in page and the issuer of its tokens, `http://localhost:8090/realms/customer`, are on the customer site.

Both realms use the login theme in `keycloak/themes/jaypay`. After a change to the theme's CSS, recreate the container with `docker compose up -d --force-recreate keycloak`, because Keycloak keeps a compressed copy of the old file.

## Realm files

`keycloak/import` holds one file for each realm: `staff.json`, `customer.json` and `partner.json`. Two steps bring them into Keycloak:

1. Keycloak starts with `--import-realm`, which creates a realm from its file only when the realm does not exist yet. A realm that exists is left as it is, and the log says `Realm 'customer' already exists. Import skipped`.
2. At each `make up`, once Keycloak is healthy, the one-shot container `keycloak-config` runs [keycloak-config-cli](https://github.com/adorsys/keycloak-config-cli) on the same files as the `admin` of the master realm, and exits. It replaces the `${...}` placeholders with its environment, sets every setting that a file holds on the running realm, its clients, roles, identity providers and the accounts the file lists, and leaves the settings that the file does not hold. The gateway starts only after it exited with 0, so `make up` fails when a file cannot be applied, and `docker compose logs keycloak-config` says why.

A change to a realm file therefore reaches the running Keycloak with the next `make up`, without dropping the `keycloak` database. What else to know:

- The tool keeps a checksum of each file in the attributes of its realm and skips a file whose content, with the placeholders replaced, it applied before. A run without a change changes nothing, and a setting changed by hand in the admin console stays until the file or the environment changes. `make smoke` reports such a difference.
- A client, role, group or identity provider that a file used to hold and no longer holds is deleted from Keycloak at the next run, because the tool keeps the names of what it applied in the realm. It deletes no account, so the customer accounts and the accounts created in the admin console stay.
- The six default staff accounts of `staff.json` carry their password with the label `initial`, which the tool sets only when it creates the account. Their name, email address, roles and whether they are enabled come from the file at every change of the file, so change those in the file and not in the admin console.
- The first run after an import adds the default client scope `service_account` to the client `jaypay-membership-service`, which the import does not, so a realm that was only imported differs from one the tool applied. The gateway starts after the tool, so no request of the sites sees the difference.
- The tool applies placeholders that look like `${NAME}`. A file that needs a literal `${` writes `$${`.

In the local cluster the same tool runs as a Job of the `keycloak` release, see [deploy/README.md](../../deploy/README.md#the-sites-and-keycloak-in-a-cluster).

## Seed data

`make seed` stops the stack, deletes the volumes of PostgreSQL, Kafka and ClickHouse, starts the stack again and fills it with the data of `scripts/stack/seed.json`: three customers, the corporate merchant `cafe@example.com`, a bank account linked to each, top-ups, remittances between members and to a bank account, and payments to the merchant. `scripts/stack/seed.py` sends every request through the customer site at `SEED_WEB_URL`, http://localhost:8090 unless set, the way the screens of the site do, so the data comes from the real flows and shows up in the event flows of the admin console. It writes to no database.

Every seeded account has the password `SEED_CUSTOMER_PASSWORD` from `infra/docker/.env`, which `scripts/stack/init-env.py` generates on the machine, so no seeded credential is committed. The seed never prints it. The data file holds made-up values only: addresses at `example.com` and bank account numbers shaped like `SEED-0000-0001`, and the seed refuses a file that breaks either rule or spends more than a wallet holds at that point. Decision [0043](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0043-seed-data-in-plain-files-with-generated-credentials.md) explains why.

Every member, account and transaction that the stack held before is gone, the Keycloak accounts of customers with them, and the staff accounts are created again from `infra/docker/.env`. The metrics and the dashboards stay. `python3 scripts/stack/seed.py` alone fills a running stack without deleting anything, and a second run of it leaves the same state. A sign-up whose address is taken signs in instead, a member with a bank account gets no second one, and each top-up, remittance and payment carries the request id `seed-<member id>-<id in the file>`, which the services answer with the first result. An account that exists with another password stops the seed before any money moves. Delete it in the Keycloak realm `customer` or give it `SEED_CUSTOMER_PASSWORD`, then run the seed again. `python3 -m unittest discover -s scripts -p 'test_*.py'` runs the tests of the seed against a fake stack, and `make verify` runs them as its `scripts` step.

## Observability

| Signal | Path | Store |
| --- | --- | --- |
| Logs | JSON lines on stdout of the services and the output of the dependency components, the `file_log` receivers of the Collector | ClickHouse `otel.otel_logs`, 72 hours |
| Traces | `tracing` with OpenTelemetry across HTTP and Kafka, OTLP HTTP, Collector | ClickHouse `otel.otel_traces`, 72 hours |
| Metrics | `/metrics` on the management port 9080 | Prometheus, 3 days |

The management port 9080 of each service container serves only health, with the liveness and readiness paths, and the Prometheus metrics. Compose publishes no host port for it: the image's `HEALTHCHECK` calls it from inside the container and Prometheus scrapes it over the Compose network. The service ports answer `/health` and `/metrics` like any unknown path. Each log record carries the trace and span id of the request that wrote it.

Prometheus loads the alert rules of `prometheus/alerts.yml` and sends the alerts to Alertmanager, which delivers them to Slack and Discord by severity when `ALERT_SLACK_WEBHOOK_URL` or `ALERT_DISCORD_WEBHOOK_URL` is set and to nobody otherwise. [docs/alerts.md](../../docs/alerts.md) lists every alert, what it means and what to do, and how the delivery works. `GatewayRateLimitFailedOpen` watches the rate limit of the gateway, which runs in the cluster only, so it never fires in Compose. `SettlementPayoutsStopped` fires while a block of every merchant is open in money-service or its payout control was not read. `LedgerDoesNotReconcile`, `LedgerEntryUnbalanced` and `LedgerNotReconciled` read the newest reconciliation of money-service, which runs every 30 minutes and when it is asked: the first fires while the ledger differs from the wallets, the second while an entry does not balance, and the third once no money-service has reconciled for 40 minutes. `BankTransferNotConfirmed` fires while a payout or a bank transfer has waited more than an hour in `BANK_TRANSFER_CLEARING` for the bank to confirm it, and `RechargeHeldInSuspense` while the amount of a failed top-up has waited more than an hour in `RECHARGE_SUSPENSE` for the bank to say whether the charge was refunded. Grafana lists them under Alerting, Alert rules, as rules of the data source Prometheus. Prometheus reads `alerts.yml` when it starts, so restart the `prometheus` container after you change it.

Grafana runs `jaypay/grafana`, which `grafana/Dockerfile` builds from the pinned `slim` image of Grafana with the ClickHouse plugin in `/usr/share/grafana/plugins`. The build downloads the plugin version that the Dockerfile pins for the architecture it builds on, checks it against the SHA-256 the Dockerfile pins for that architecture, and fails on any other file. Grafana checks the signature of the plugin when it loads it. The image also updates the Alpine packages, takes only the bundled plugins `prometheus` and `canvas` from the full image of the same version, and turns off the plugin catalog, the plugin installs at the start, the retrieval of the signing key and the checks for updates, so it makes no call to grafana.com. To move to another plugin version, take the `sha256` of `linux-amd64` and `linux-arm64` from `https://grafana.com/api/plugins/grafana-clickhouse-datasource/versions/<version>`, download both files and check them, then set the version and both checksums in the Dockerfile. Dependabot moves the Grafana image itself.

Grafana provisions the Prometheus, Alertmanager and ClickHouse data sources and four dashboards in the JayPay folder: the service overview (availability, HTTP, Kafka and connection pools), logs (filter by service, text or trace id) and traces (recent traces, the waterfall of one trace and its logs) and JayPay flows (how each flow ends, the refusal and failure reasons, the work that waits for a person, the calls between services that got no answer or a 5xx, the requests a service received again under a request id it already held, and the reconciliation). Each has the variable Environment, which in Compose offers `compose` for the logs and traces and only All for the metrics, see [deploy/README.md](../../deploy/README.md).

## Environment

`.env` holds secrets only. Everything else is fixed in `compose.yaml`, and a service receives a variable only when its configuration reads it and the value differs from its default.

| Key | Purpose | Required | Example |
| --- | --- | --- | --- |
| `POSTGRES_PASSWORD` | Password of the PostgreSQL user `jaypay`, used by every service that has a database except wallet-service and money-service, and by `money-bootstrap` | yes | 48 hex characters |
| `VAULT_TOKEN` | Root token of the Vault dev server, used only by `vault/encryption-key.sh` inside the Vault container | yes | 48 hex characters |
| `VAULT_MEMBERSHIP_TOKEN` | Vault token of membership-service, which may only read `kv-v1/data/encrypt/dbkey`. `vault/encryption-key.sh` creates it when Vault starts | yes | 48 hex characters |
| `ENCRYPTION_KEY` | AES key written to Vault at `kv-v1/data/encrypt/dbkey` when Vault starts; membership-service encrypts member data with it and refuses to start without it | yes | 32 hex characters |
| `PAYMENT_WEBHOOK_ENCRYPTION_KEY` | AES-GCM key with which payment-service seals the signing secret of every merchant webhook endpoint before it stores it; payment-service refuses to start without it, and a new key cannot open the secrets sealed with the old one | yes | 32 hex characters |
| `CUSTOMER_ACCOUNTS_CLIENT_SECRET` | Secret of the Keycloak client `jaypay-membership-service`, with which membership-service creates the account of a new member in the realm `customer`. The realm import sets it | yes | 48 hex characters |
| `CLICKHOUSE_PASSWORD` | Password of the ClickHouse user `otel`, used by the Collector and `make smoke` | yes | 48 hex characters |
| `CLICKHOUSE_GRAFANA_PASSWORD` | Password of the ClickHouse user `grafana`, which may only read the `otel` database, used by the Grafana datasource | yes | 48 hex characters |
| `SETTLEMENT_COPY_PASSWORD` | Password of the PostgreSQL roles `clickhouse_payment` and `clickhouse_money`, which may only `SELECT` what the reports of the settlement site need. `postgres/create-databases.sh` sets it when PostgreSQL starts, and `settlement-clickhouse` copies the tables with it | yes | 48 hex characters |
| `WALLET_DATABASE_PASSWORD` | Password of the PostgreSQL user `wallet`, which owns the database `wallet` and may sign in to no database of another service, used by wallet-service. `postgres/create-databases.sh` sets it when PostgreSQL starts | yes | 48 hex characters |
| `MONEY_DATABASE_PASSWORD` | Password of the PostgreSQL user `money_service`, which owns nothing and holds only what the migrations of money-service grant it. `postgres/create-databases.sh` sets it when PostgreSQL starts. money-service signs in with it, and no other workload may | yes | 48 hex characters |
| `MONEY_MIGRATOR_PASSWORD` | Password of the PostgreSQL user `money_migrator`, which may become `money_owner`, the owner of the database `money`, to migrate it. `postgres/create-databases.sh` sets it when PostgreSQL starts. `money-migrate` signs in with it | yes | 48 hex characters |
| `SETTLEMENT_READ_MODEL_PASSWORD` | Password of the user `settlement_site` of `settlement-clickhouse`, which may only read the copies, used by payment-service | yes | 48 hex characters |
| `GRAFANA_ADMIN_PASSWORD` | Password of the Grafana `admin` account, the only one that may change dashboards or datasources; anonymous visitors are viewers | yes | 48 hex characters |
| `KEYCLOAK_ADMIN_PASSWORD` | Password of the Keycloak `admin` account in the master realm, which Keycloak creates on its first start | yes | 24 random characters |
| `STAFF_ADMIN_USERNAME`, `STAFF_ADMIN_PASSWORD` | The admin account the realm import creates in Keycloak | yes | `admin-` and 6 hex characters, 24 random characters |
| `STAFF_OPERATOR_USERNAME`, `STAFF_OPERATOR_PASSWORD` | The operator account the realm import creates in Keycloak | yes | `operator-` and 6 hex characters, 24 random characters |
| `STAFF_VIEWER_USERNAME`, `STAFF_VIEWER_PASSWORD` | The viewer account the realm import creates in Keycloak | yes | `viewer-` and 6 hex characters, 24 random characters |
| `SEED_CUSTOMER_PASSWORD` | Password of every customer account that `make seed` signs up in the realm `customer`. Only `scripts/stack/seed.py` reads it | for `make seed` | 24 random characters |
| `ALERT_SLACK_WEBHOOK_URL` | Incoming webhook of the Slack channel that Alertmanager sends the alerts to. Empty sends nothing to Slack | no | the address Slack gives the webhook |
| `ALERT_DISCORD_WEBHOOK_URL` | Webhook of the Discord channel that Alertmanager sends the alerts to. Empty sends nothing to Discord | no | the address Discord gives the webhook |
| `SHOP_JAYPAY_API_KEY` | The API key with which shop-server opens checkout sessions as the merchant `third-shelf@example.com`. Empty at first, because the key exists only after that merchant created it: `make shop-key` creates it in the running stack and writes it here. With an empty value the demo shop runs and opens no checkout | for a payment on the demo shop | written by `make shop-key` |

`python3 scripts/verify/check-env.py .` checks that `compose.yaml` and `.env.example` name the same keys, apart from the keys that only `scripts/stack/seed.py` reads, and that every variable a service receives is one the service reads without repeating its default. `make verify` runs it as the `env` step.
