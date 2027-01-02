# Quality

What is tested how, and which claim has which evidence. The detail is in [testing](../testing.md), [load](../load.md), [traffic](../traffic.md) and The gate of [CONTRIBUTING](../../CONTRIBUTING.md#the-gate).

## Current Architecture

```mermaid
flowchart TB
  unit[Unit tests of the domain] --> integration[Tests of a service against PostgreSQL and Kafka in containers]
  integration --> fault[Fail points and property tests over orders of events]
  fault --> smoke[Smoke test of the whole stack on Compose and on the local cluster]
  smoke --> traffic[Traffic with faults of the bank, and a check of the money]
  traffic --> load[Load measurements against a baseline]
```

Current. Each layer costs more to run and runs less often than the one before it.

- **The invariants of money**: every move happens once, the ledger balances, and the wallets, the ledger and the books of the other side agree. The tests state them as checks after every case, not as examples.
- **Faults on purpose**: a process is stopped before and after every write and every call, the network loses or delays an answer, and requests arrive in any order and at the same moment.
- **Answers**: a service compares the status and the body of each answer with a file, so a change of an answer is a change of that file.
- **Contracts**: the events are checked against their schemas, and the list of endpoints in [the API contract](../api-contract.md) is written from the code.
- **The gate**: `make verify` runs every check, and a self-test plants a fault for each one to show that it fails.
- **Rules**: a failing test first, and a test that waits on time runs at least five times before a push.
- **Load**: a tool measures top-ups, payments and remittances a second against a baseline that names its machine.

## Assessment

| Fault or claim | State | Evidence and scope |
| --- | --- | --- |
| A process dies between two writes or around a call | Verified | `tests/failpoints.rs` of money-service, remittance-service, payment-service and banking-service |
| Requests, repeats and background rounds arrive in any order | Verified | `tests/orders_of_events.rs` of three services, up to 30 events a case |
| The network loses, delays or resets an answer of the bank | Verified | `tests/network_faults.rs` of money-service |
| Every connection of the pool is in use, or a lock is held | Verified | `tests/database_pool.rs` and `tests/database_locks.rs` of the shared library, and the tests of the services [testing](../testing.md) names |
| Kafka delivers a record again or one that cannot be read | Verified | `tests/kafka.rs` of the two readers |
| A whole stack under traffic with faults of the bank | Partial | `make traffic` checks the money. A person starts it, and no workflow does |
| Two transactions deadlock | Partial | It is counted and answered. `tests/lock_order.rs` of money-service checks the order of the wallet and the balance rows, and nothing checks the order of the other locks |
| The steps of a stop, a lift and a second attempt at the bank arrive in any order | Partial | The `models` step checks the settlement rules described in [testing](../testing.md#models). The models are apart from the code, and [#729](https://github.com/chrysaor/jaypay-rs/issues/729), [#730](https://github.com/chrysaor/jaypay-rs/issues/730) and [#731](https://github.com/chrysaor/jaypay-rs/issues/731) add the tests of the code |
| CI tests offline knowledge lookup even when no backend crate changed | Verified | The independent `knowledge` job runs `make knowledge` with the agent lockfile. |
| The stack runs slow, with restarts and a stepping clock | Planned | [#344](https://github.com/chrysaor/jaypay-rs/issues/344) |
| The sites work in a browser | Planned | [#343](https://github.com/chrysaor/jaypay-rs/issues/343) |
| PostgreSQL fails over or loses its volume | Not Implemented | [#240](https://github.com/chrysaor/jaypay-rs/issues/240) plans the drill |
| A zone or the cluster is lost | Not Implemented | No issue yet |
| A goal for latency or throughput is stated | Not Implemented | The baseline says what the stack does, not what it must do |

## Target Architecture

- A check before each release runs the stack slow, with restarts and a clock that steps, [#344](https://github.com/chrysaor/jaypay-rs/issues/344).
- Browser tests cover the settlement site, approvals, refunds, the merchant console and the shop, [#343](https://github.com/chrysaor/jaypay-rs/issues/343).
- Every service describes its endpoints in OpenAPI, [#245](https://github.com/chrysaor/jaypay-rs/issues/245).
- Proposed, not decided: goals for latency and throughput that a release is measured against.

## Architecture Evolution

| Release | Change | Record |
| --- | --- | --- |
| 0.11.0 | cargo-deny runs in the gate | [0021](../decisions/archive/0.11.0/0021-cargo-deny-checks-the-rust-dependencies.md) |
| 0.16.0 | CI runs the self-test of the gate when the checks can change | [0105](../decisions/archive/0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) |
| 0.16.0 | The schemas of the events are files that the gate holds to the code | [0109](../decisions/archive/0.16.0/0109-the-schemas-of-the-events-are-files-in-the-repository-and-no-registry-server-runs.md) |
| 0.17.0 | The delivery of the facts of the ledger is checked by the ids of the events | [0116](../decisions/archive/0.17.0/0116-the-delivery-of-the-facts-of-the-ledger-is-checked-by-the-ids-of-the-events-not-by-their-count.md) |
| 0.19.0 | The tests describe each service in its own terms, without the Java release | [#410](https://github.com/chrysaor/jaypay-rs/issues/410) |

The [retrospectives](../retrospectives/README.md) name the tests that were added after a bug passed the gate.

## Next Steps

- [#344](https://github.com/chrysaor/jaypay-rs/issues/344): the slow stack.
- [#343](https://github.com/chrysaor/jaypay-rs/issues/343): the browser tests.
- [#245](https://github.com/chrysaor/jaypay-rs/issues/245): OpenAPI.
