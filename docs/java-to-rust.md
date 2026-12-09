# From Java to Rust

JayPay 0.9.0 is the last release of the Java version, eight Spring Boot services on Axon Framework. JayPay 0.10.0 is the first release in which every service is Rust. This page says why the backend moved and what the move changed, with measurements of both releases on one machine.

## Why the backend moved

The owner decided it on 2026-11-30 and gave two reasons, recorded in [decision 0070 of the Java version](https://github.com/chrysaor/JayPay/blob/master/docs/decisions/0070-java-version-frozen-and-continued-in-rust.md):

- The owner is learning Rust.
- The owner wants to publish parts of the backend as libraries. The first of them is the crate [outlast](https://github.com/chrysaor/outlast), first published as `durably`, which left this repository for its own in 0.15.0.

Smaller images and less memory were not among the reasons. They are results, and the rest of this page measures them.

## What changed, in short

| | Java 0.9.0 | Rust 0.10.0 |
| --- | --- | --- |
| Image of one service, sum of its layers | 284 to 298 MB | 13 to 17 MB |
| Images of the eight services, each shared layer counted once | 300 MB | 68 MB |
| Memory of one service after the smoke test | 302 to 365 MiB | 1.8 to 3.3 MiB |
| Memory of the eight services after the smoke test | 2738 MiB | 21 MiB |
| Memory of the whole Compose stack after the smoke test | 6131 MiB | 2041 MiB |
| Start of one service | 10.3 to 11.0 s | 0.09 to 0.17 s |
| `make up` from empty volumes until every container is healthy | 49 s | 32 s |
| Containers in the Compose stack | 23 | 21 |

The answers of the services did not change. Both releases pass their own `make smoke`, and the Rust services answer the endpoints of [api-contract.md](api-contract.md), which lists the endpoints of 0.9.0.

Request latency and throughput were not measured, so this page does not say which version answers faster.

## Images

The size of an image is the sum of the sizes of its layers, as `docker history` reports them.

| Service | Java 0.9.0 | Rust 0.10.0 |
| --- | --- | --- |
| banking-service | 283.8 MB | 13.9 MB |
| membership-service | 284.7 MB | 14.5 MB |
| money-service | 283.8 MB | 16.6 MB |
| payment-service | 283.8 MB | 15.5 MB |
| remittance-service | 283.7 MB | 15.5 MB |
| money-query-service | 298.3 MB | 14.7 MB |
| money-aggregation-service | 283.7 MB | 12.6 MB |
| event-flow-service | 283.7 MB | 14.8 MB |
| Sum of the eight | 2285 MB | 118 MB |
| Each shared layer counted once | 300 MB | 68 MB |

The last row is what a node stores and pulls. The Java images share the layers of the runtime and of the libraries, so eight of them take little more than one. One image is 20 times smaller in Rust, and the eight together are 4.4 times smaller.

What the image of banking-service holds:

| Part | Java 0.9.0 | Rust 0.10.0 |
| --- | --- | --- |
| Runtime | 131 MB, a JDK that `jlink` reduced | none |
| Libraries | 121 MB of jars: Spring Boot, Axon, the Kafka client, Hibernate, the JDBC driver | inside the binary |
| Code of the service | 0.15 MB of classes | 6.8 MB, one statically linked binary with its libraries |
| Base image and the busybox of the health check | 31 MB, distroless with glibc | 7 MB, distroless static |

The Java image is large because a Java program needs a JVM and carries each library as a whole jar. A Rust binary needs no runtime, and the linker keeps only the functions that the service calls.

## Memory

Memory is what `docker stats` reports for each container of the Compose stack, once 60 seconds after `make up` and once right after `make smoke`.

| Service | Java 0.9.0, idle | Java 0.9.0, after the smoke | Rust 0.10.0, idle | Rust 0.10.0, after the smoke |
| --- | --- | --- | --- | --- |
| banking-service | 331 MiB | 363 MiB | 2.1 MiB | 2.6 MiB |
| membership-service | 322 MiB | 355 MiB | 1.9 MiB | 2.9 MiB |
| money-service | 339 MiB | 365 MiB | 2.5 MiB | 3.3 MiB |
| payment-service | 323 MiB | 333 MiB | 2.4 MiB | 3.1 MiB |
| remittance-service | 323 MiB | 334 MiB | 1.9 MiB | 2.5 MiB |
| money-query-service | 332 MiB | 348 MiB | 2.0 MiB | 2.2 MiB |
| money-aggregation-service | 298 MiB | 302 MiB | 1.7 MiB | 1.8 MiB |
| event-flow-service | 331 MiB | 339 MiB | 2.3 MiB | 2.5 MiB |
| The eight services | 2599 MiB | 2738 MiB | 17 MiB | 21 MiB |
| The whole stack | 5949 MiB | 6131 MiB | 1966 MiB | 2041 MiB |

The Java services already ran with the smaller JVM settings of [decision 0064 of the Java version](https://github.com/chrysaor/JayPay/blob/master/docs/decisions/0064-requests-near-measured-use.md), the serial collector, a 48 MiB code cache and the C1 compiler alone. A JVM keeps a heap, the metadata of every loaded class and the compiled code in memory before the service handles a request. A Rust service holds its binary, three database connections and the requests in flight.

The whole stack lost 4090 MiB. The services account for 2717 MiB of it. Axon Server, 711 MiB, and DynamoDB Local, 92 MiB, left the stack, because the event store, the saga and the region totals run on PostgreSQL, see decision [0015](decisions/archive/0001-0050/0015-the-stack-runs-every-service-from-the-rust-images.md).

The memory of the stack now belongs to what the services depend on. After the smoke test Keycloak used 547 MiB, Kafka 374 MiB, Grafana 291 MiB, kafka-ui 269 MiB, ClickHouse 161 MiB, the gateway 109 MiB and PostgreSQL 106 MiB.

### On the local cluster

`make k8s-up` runs three environments on one kind node. The values are what `crictl stats` reports for each container, so each cell is the range over the three environments.

| Service | Rust 0.10.0, idle | Rust 0.10.0, after the smoke |
| --- | --- | --- |
| banking-service | 1.8 to 1.9 MB | 2.4 to 2.7 MB |
| membership-service | 1.9 to 2.5 MB | 2.9 to 3.5 MB |
| money-service | 2.2 to 9.1 MB | 3.4 to 10.1 MB |
| payment-service | 2.0 to 2.9 MB | 2.8 to 3.8 MB |
| remittance-service | 1.9 to 7.1 MB | 2.6 to 8.4 MB |
| money-query-service | 1.9 to 2.4 MB | 2.2 to 2.7 MB |
| money-aggregation-service | 1.7 to 5.7 MB | 1.7 to 5.8 MB |
| event-flow-service | 1.9 to 2.0 MB | 2.4 to 2.6 MB |

The Java version was not run on the cluster again, because its cluster scripts use minikube and 0.10.0 uses kind. Decision 0064 of the Java version records what it needed there: a request of 384 MiB for each service and about 5.3 GiB for one environment.

A service of 0.10.0 requests 64 MiB and is limited to 64 MiB, where a Java service requested 384 MiB. The eight services reserve 512 MiB of an environment, not about 3 GiB.

## Start

| | Java 0.9.0 | Rust 0.10.0 |
| --- | --- | --- |
| One service | 10.3 to 11.0 s | 0.09 to 0.17 s |
| `make up` from empty volumes | 49 s | 32 s |
| `make k8s-up`, three environments | not measured | 263 s |

The Java value is the time that Spring Boot logs as `Started ... in`, and the JVM had run about half a second longer. The Rust value is the time from the start of the container to the log line `started` of the service.

`make up` gained less than the services did, because it also waits for Keycloak, Kafka and the other dependencies, which are the same in both releases.

## How it was measured

- Both releases ran on 2026-12-02 on the same machine, an arm64 Docker VM with 6 CPUs and 21.45 GiB of memory, one after the other and never at the same time.
- The Java images are those of `v0.9.0` on ghcr.io, checked by digest, and ran from the Compose file of the tag `v0.9.0`. The Rust images are built by `make images` from the head of `release/0.10.0`.
- Each stack started from empty volumes with `make up`, was read after 60 seconds, ran its own `make smoke`, and was read again. Both smoke tests passed.
- Every value comes from one run. A second run moves the memory of a service by a few MiB in Java and by under 1 MiB in Rust.
- The two smoke tests are not the same script. The one of 0.10.0 grew with the release, so the two do not put the same load on the services, and their run times, 125 s and 126 s, do not compare the releases.

## What each service keeps of the Java version

### membership-service

The code is in `backend/services/membership-service`. The top-up saga of money-service reads the member from `GET /memberships/{membershipId}`, which answers 404 for a member that does not exist and `valid` for one that does. The first migration is the Java 0.9.0 schema with `if not exists`, and it leaves `flyway_schema_history` as it is, because the Java image takes such a database over at version 1 and runs `V2` again without harm. The service takes member ids from `membership_seq` in blocks of 50 the way Hibernate does, so the Java image and the Rust version can run on one database without taking the same id. `tests/java_schema.rs` starts the Java image of 0.9.0 with Vault and a stand-in for Keycloak on the same database, and checks that each version starts on the database the other left, reads the emails the other encrypted, and answers the same members and refusals. The Java image runs there without the migration that drops what only the Java version read, because it does not start on a database without those tables, and a test that applies every migration checks that they are gone.

### money-service

The code is in `backend/services/money-service`. An amount is at most `AMOUNT_MAX`, 10000000, a constant in `src/lib.rs`, where the Java version read `MONEY_AMOUNT_MAX`. `POST /money/create-member-money` stores a new wallet with a random UUID as `aggregate_identifier`, the column where the Java version kept the id of its aggregate, and keeps the identifier of a wallet that already has one. `POST /money/member-money` answers the wallets in the order of `member_money_id`. The first migration is the Java 0.9.0 schema with `if not exists`. It creates the ledger tables and writes the opening entries of `V2` only when `ledger_entry` does not exist, and it writes a Flyway baseline at version 3 when `flyway_schema_history` holds no row, so the Java image starts on a database that Rust made or that 0.7.0 left without running `V2` on it, see decision [0011](decisions/archive/0001-0050/0011-money-service-leaves-a-flyway-baseline-at-version-3.md). The second migration adds the tables `durably_outbox`, `durably_inbox`, `durably_deadline` and `durably_saga`, which 0.17.0 renames to `outlast_*`, of the crate `outlast`. `tests/java_schema.rs` starts the Java image of 0.9.0 without a Kafka broker and with a stand-in for membership-service on the same database, and checks that each version starts on the database the other left, the schema of 0.7.0 among them, reads the wallets, changes and entries the other stored, and answers the same changes, payouts, reconciliations and refusals. The Java image runs there without the migration that drops what only the Java version read, because it does not start on a database without those tables, and a test that applies every migration checks that they are gone. The Java image answers `POST /money/increase-eda` there only with a refusal, a repeat or 503 `REGISTERED_ACCOUNT_NOT_CONFIRMED`, so the test compares those answers and `tests/recharge_saga.rs` checks the saga. `tests/network_faults.rs` puts Toxiproxy, in a container started by Testcontainers, between money-service and the code of banking-service, which runs in the test on a database of its own with a bank that records every transfer. It loses the answer of the charge, loses the answer of the charge and then of the rollback, delivers the answer of the charge only after the deadline passed, and resets the connection. Each test first checks that the top-up does not go on while the fault lasts, then removes the fault and checks that the bank moved the charge once and the refund at most once, that the wallet was credited at most once, that the top-up ended without a review and that the ledger reconciles with nothing in suspense.

### money-query-service

- The first migration is the Java 0.9.0 schema with `if not exists`, so the service takes over a database the Java version made. `tests/java_schema.rs` migrates the schema of 0.7.0 with its rows and checks that what only the Java version read is gone. `tests/kafka.rs` sends top-ups through the Kafka transport of money-service and checks that each is counted once, also after the offsets are lost.
