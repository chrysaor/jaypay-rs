# Data and events

Where the record of the money is, who owns which data and what a message guarantees. The detail is in [message guarantees](../message-guarantees.md), [events](../events.md), [change records](../change-records.md) and the Ledger section of [flow states](../flow-states.md#ledger).

## Current Architecture

```mermaid
flowchart LR
  request[Request with an id] --> tx[One transaction: the state, the ledger entry, the message]
  tx --> outbox[(Outbox and events in PostgreSQL)]
  outbox -->|at least once| kafka[(Kafka)]
  kafka --> inbox[Reader with an inbox]
  inbox --> readmodel[(Read model)]
  tx -.->|best effort| steps[Flow steps for the admin console]
```

Current.

- **Ownership**: a service reads and writes only its own database. Another service asks over HTTP or follows events.
- **The ledger**: money-service keeps a double-entry journal, and the journal is the authority for every balance. A wallet also records an event for each reason its balance changes. A hold sets an amount of a wallet aside without an entry, a debit takes only the balance less what is held, and the capture of a hold records its entry in the transaction that ends the hold. A hold nobody ended by its time is expired by a round of money-service, which gives the amount back to what is available.
- **Identity of a change**: every change of money has a request id that is a key of a table whose rows are never deleted, so a repeat at any age moves nothing. A command to the ledger is stored with a fingerprint of its payload, and the same id with another payload is refused.
- **Facts of the ledger**: each posted entry writes its fact, `ledger.entry-posted`, to the outbox in its own transaction and keeps the id of the event, and the fact reaches `jaypay.ledger.entries` at least once. A caller that lost the answer of a command asks the ledger for its result by its identity. wallet-service is the first reader of the facts: the saga of a top-up takes the fact of its credit, hold or release from an inbox to the same transition as the answer, and the first of the two moves it.
- **Two guarantees**: a message whose loss would change money waits in a table written in the same transaction and is sent at least once. A flow step only shows what happened and is dropped when Kafka does not take it.
- **Readers**: a reader refuses a second copy by its inbox, parks a record it cannot read in a table and goes on.
- **Events**: one envelope with a version. The schemas are files in this repository, and no registry runs.
- **Schema**: a change only goes forward, and the previous release must run on the schema a release leaves. Service code holds every rule, and no trigger does.
- **Who changed what**: a change by a person is stored with the person, the reason and the proof, in the transaction of the change.
- **The stops of the payouts**: one row of payment-service says which service decides whether a new payout starts, and it moves only forward, from payment-service through a pause to money-service. payment-service starts a new payout only once the row says money-service, and closes in every other state. money-service keeps one control row that every new payout entry reads in its own transaction, and one block for each cause, see [0174](../decisions/archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) and [0175](../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md). A database that nobody used starts with money-service: its migration enforces the control, and payment-service adopts it once before its first payout, see [0210](../decisions/0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md). An environment that was used before is handed over with 0.21.0 by its own decision, and payment-service does not start on it before that, see [0211](../decisions/0211-payment-service-does-not-start-on-payout-stops-that-were-not-handed-over.md).
- **The quote of a payout**: payment-service keeps a generation and the fee with each quote of a payout and takes an answer of the ledger only for the generation it was asked with, so an answer about an earlier quote changes nothing and no transfer is asked for a quote the ledger did not answer as recorded, see [0176](../decisions/archive/0.21.0/0176-a-payout-is-asked-by-the-generation-of-its-quote.md).
- **The side of a refund**: whether a refund is before or after the payout of its payment is decided by money-service under the lock of the debit, and payment-service follows the answer. Each refund keeps the side it was asked with, see [0177](../decisions/archive/0.21.0/0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md). A database that never sent a refund starts this way. One that did is turned with 0.21.0, and until then payment-service does not start on it, see [0214](../decisions/0214-payment-service-sends-a-refund-only-by-the-ledger-and-does-not-start-on-a-database-that-was-not-turned-to-it.md).
- **Kept periods**: ended sagas and handled messages 30 days, the broker 7 days, the identity of a financial command as long as its record.

## Assessment

| Capability | State | Evidence and scope |
| --- | --- | --- |
| The balances, the ledger and the books of the other side agree after any order of requests, repeats and background rounds | Verified | `tests/orders_of_events.rs` of money-service, remittance-service and payment-service: property tests against PostgreSQL with stand-ins for the other services |
| A repeat of a message moves no money at any age | Verified | The test [message guarantees](../message-guarantees.md) names, for the receiver that also deletes rows |
| A merchant whose books and ledger disagree is held, and only that merchant | Verified | `tests/merchant_reconciliation.rs` and `tests/settlement.rs` of payment-service |
| The inbox keeps a message longer than the broker keeps a record | Verified | The gate fails when a broker names no retention or one that is not shorter than the kept period |
| The schemas of the events match what the producers write | Verified | `tests/event_schemas.rs`, `tests/shapes.rs`, and `scripts/verify/events.py` in the `docs` step |
| Each minute one run reconciles the ledger over every instance, and a run that does not complete never passes | Verified | `tests/reconciliation_runs.rs` of money-service, [0163](../decisions/archive/0.20.0/0163-a-reconciliation-of-the-ledger-is-a-kept-run-that-one-instance-claims-for-each-minute.md) |
| A stop of the payouts and a new payout entry are ordered by one row, and a block is lifted only by what its cause allows | Verified | `tests/payout_control.rs` and `tests/reconciliation_runs.rs` of money-service, [0174](../decisions/archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) |
| After the handover of 0.21.0 only the control of money-service decides a new payout, and the stops kept in payment-service are history | Verified | `tests/payout_authority.rs` of payment-service on the rows that a handover with 0.21.0 left, and `tests/payout_control_of_money.rs`, with money-service on its own database, [0175](../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md) and [0213](../decisions/0213-payment-service-starts-a-payout-only-by-the-payout-control-of-money-service.md). No environment is handed over yet |
| The lines of each currency add up to 0 by themselves, an entry without lines and a line of an unknown account type are found, and every account type states its control | Verified | `tests/reconciliation_invariants.rs` of money-service, [0164](../decisions/archive/0.20.0/0164-the-reconciliation-of-the-ledger-checks-each-currency-by-itself-and-every-account-type-states-its-control.md) |
| The ledger is compared with the balance of the bank | Implemented | [0080](../decisions/archive/0.15.0/0080-money-service-compares-the-bank-account-of-the-ledger-with-the-balance-of-the-bank.md). It reads the whole ledger, [#457](https://github.com/chrysaor/jaypay-rs/issues/457) |
| Every event is written in the envelope | Partial | Readers take both shapes. [Events](../events.md) says where the producers stand, [#413](https://github.com/chrysaor/jaypay-rs/issues/413) |
| A released migration does not change | Verified | The `migrations` step of the gate |
| money-service serves only on the migrations it was built with | Verified | `tests/start_checks.rs` of money-service, [0196](../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md) |
| The previous release runs on the new schema | Implemented | A rule of [CONTRIBUTING](../../CONTRIBUTING.md#schema-changes). No check starts the previous image on the new schema |
| A top-up moves once, whether the answer of the ledger or the fact of its entry comes first, and a repeat of the fact moves nothing | Verified | `tests/top_up_saga.rs` of wallet-service against PostgreSQL, with the record built by the type money-service writes with |
| Each top-up of wallet-service is compared with what the ledger keeps of it, and each entry of a top-up in the journal with the top-ups, in a pass that starts every hour and goes on across instances | Partial | `tests/ledger_pass.rs` of wallet-service against PostgreSQL and the routes of money-service. A pass has no common cutoff and notices a restore of the ledger only by a watermark that goes back, see [limitations](../limitations.md#wallet-service). Decided in [0208](../decisions/0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md) and [0209](../decisions/0209-a-pass-over-the-top-ups-goes-on-across-instances-and-a-finding-is-cleared-only-when-seen-mended.md), [#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| Each payment of payment-service is compared once with what the ledger keeps of its debit, and again while it is open or differs, each new entry of a payment or a refund in the journal with the payments and the refunds, and each refund with what the ledger recorded of it, in a pass that starts every hour and goes on across instances | Partial | `tests/ledger_pass.rs`, `tests/ledger_walk.rs`, `tests/refunds_against_the_ledger.rs` and `tests/refund_entries.rs` of payment-service with money-service on PostgreSQL. A pass speaks only for the payments, the refunds and the entries it read, and after a dump into another server the journal cannot be walked for a time, see [limitations](../limitations.md#payment-service). Decided in [0215](../decisions/0215-the-check-of-the-payments-reads-what-is-new-and-a-pass-speaks-only-for-what-it-read.md), [0216](../decisions/0216-a-place-in-the-journal-is-given-up-for-good-and-an-entry-without-a-payment-is-asked-for-again.md) and [0218](../decisions/0218-the-refunds-are-checked-by-the-pass-over-the-payments-and-a-phase-clears-only-what-it-judged.md), [#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| Each reader applied every event the ledger published | Planned | Decided in [0116](../decisions/archive/0.17.0/0116-the-delivery-of-the-facts-of-the-ledger-is-checked-by-the-ids-of-the-events-not-by-their-count.md), [#453](https://github.com/chrysaor/jaypay-rs/issues/453) |
| A database is restored to a point in time | Planned | [#240](https://github.com/chrysaor/jaypay-rs/issues/240). Today nothing copies the data volume, see [cluster state](../cluster-state.md#gaps) |

## Target Architecture

- The ledger publishes each posting as a fact and answers the result of a command by its identity, [#359](https://github.com/chrysaor/jaypay-rs/issues/359).
- Money-service can store immutable cash allocations that tie bank transactions to expected movements and ledger lines. The allocation path is exercised in tests. [0200](../decisions/0200-cash-reconciliation-allocates-each-movement-once.md)
- banking-service keeps the list of the statements the bank issued, apart from the statements it received, and offers both to money-service, which reads them each minute, verifies that no day is missing and that each opens with the close of the day before, and pins them in `cash_statement_pin`. Nothing matches the lines with the ledger yet, and the daily comparison of the balances still decides, [#687](https://github.com/chrysaor/jaypay-rs/issues/687).
- Money-service tests exercise the shared PostgreSQL budget for first payout attempts. Each reservation records the payment and attempt once under the currency and merchant limits. [0203](../decisions/0203-payout-reservations-share-a-durable-budget.md)
- Banking-service tests record the first payout attempt with an immutable reference to the merchant’s destination registration. A repeat keeps the original destination. [0204](../decisions/0204-banking-keeps-the-first-payout-attempt.md)
- Isolated tests use a verified cancellation from the simulated bank to release unresolved payout usage once. The original round still counts the reservation. The release path runs only in the `failpoints` build. [0206](../decisions/0206-recover-a-prepared-payout-without-repeating-permission-to-send.md)
- Isolated tests in the `failpoints` build confirm a verified movement from the simulated bank. The ledger records the evidence and posting together and releases unresolved usage once. The original charge still counts in the same round. See the [tests](../testing.md#models).
- The ledger accepts an authenticated payout receipt for a reserved attempt. It commits the bank transaction, confirmation command and net posting together. Exact retries acknowledge one movement. The sender remains off.
- Isolated tests in the `failpoints` build record a full return from the simulated bank as a reversal of the payout confirmation. The reversal reopens the original clearing balance and preserves the original confirmation and round charge. See the [tests](../testing.md#models).
- Banking-service tests append each inquiry observation to its original payout attempt. The ledger requires separately verified evidence to confirm a movement or release unresolved usage. [0206](../decisions/0206-recover-a-prepared-payout-without-repeating-permission-to-send.md)
- Banking-service tests preserve the first reason, assignee and review deadline for a held payout attempt. A saved case blocks new recovery and proof reads while inquiry observations continue. See the [tests](../testing.md#models).
- Isolated tests apply the bank case to the ledger under the same locks as the first payout grant. Once the ledger commits the hold, new grants and payout resolutions are blocked. An earlier grant keeps its charge and remains inquiry only. See the [tests](../testing.md#models).
- A projection runner follows the events with one position, a lease and a rebuild without downtime, [#219](https://github.com/chrysaor/jaypay-rs/issues/219), and a member reads one list of everything that moved their money from it, [#218](https://github.com/chrysaor/jaypay-rs/issues/218).
- A check compares the ids the ledger published with the ids each reader applied, [#453](https://github.com/chrysaor/jaypay-rs/issues/453).
- Proposed, not decided: whether the outbox worker or change data capture carries the messages, [#417](https://github.com/chrysaor/jaypay-rs/issues/417).

## Architecture Evolution

| Release | Change | Record |
| --- | --- | --- |
| 0.10.0 | A credited top-up reaches Kafka through the outbox, at least once, and the reader counts it once through an inbox | [0013](../decisions/archive/0.10.0/0013-a-credited-top-up-goes-to-kafka-through-the-outbox.md), [0014](../decisions/archive/0.10.0/0014-money-query-service-counts-region-totals-in-postgres-from-zero.md) |
| 0.13.0 | State is event sourced on an event store of our own in PostgreSQL | [0034](../decisions/archive/0.13.0/0034-state-is-event-sourced-on-a-store-of-our-own.md) |
| 0.16.0 | The journal of the ledger is the authority | [0087](../decisions/archive/0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) |
| 0.16.0 | One envelope with a version, schemas as files, parked records, and a check of the kept periods | [0108](../decisions/archive/0.16.0/0108-every-event-has-one-envelope-with-a-version-and-readers-learn-it-a-release-before-producers-write-it.md), [0109](../decisions/archive/0.16.0/0109-the-schemas-of-the-events-are-files-in-the-repository-and-no-registry-server-runs.md), [0106](../decisions/archive/0.16.0/0106-a-reader-parks-a-record-it-does-not-take-in-a-table-of-its-own-database.md), [0107](../decisions/archive/0.16.0/0107-the-broker-names-how-long-it-keeps-a-record-and-a-check-compares-it-with-the-inbox.md) |
| 0.17.0 | The readers of a service are a Kafka consumer group | [0114](../decisions/archive/0.17.0/0114-the-readers-of-a-service-are-a-kafka-consumer-group-and-the-broker-holds-their-offsets.md) |
| 0.17.0 | The identity and the result of a financial command are kept as long as the record | [0118](../decisions/archive/0.17.0/0118-the-identity-and-the-result-of-a-financial-command-are-kept-as-long-as-the-financial-record.md) |
| 0.18.0 | A command to the ledger carries a fingerprint, and the code keeps the balance row of a merchant | [0128](../decisions/archive/0.18.0/0128-a-command-to-the-ledger-is-recorded-with-a-fingerprint-of-its-payload.md), [0129](../decisions/archive/0.18.0/0129-the-code-of-the-ledger-keeps-the-balance-row-of-a-merchant-and-no-trigger-does.md) |
| 0.19.0 | The code of the ledger checks an entry before it is recorded | [0138](../decisions/archive/0.19.0/0138-the-code-of-the-ledger-checks-an-entry-before-it-is-recorded-and-no-function-or-trigger-of-the-database-does.md) |
| 0.19.0 | A hold sets money of a wallet aside, and a debit leaves it alone | [0140](../decisions/archive/0.19.0/0140-a-hold-sets-money-of-a-wallet-aside-and-names-where-its-capture-goes.md), [0142](../decisions/archive/0.19.0/0142-a-hold-on-what-a-merchant-is-owed-is-released-or-expires-and-is-never-captured.md) |
| 0.19.0 | Each posted entry of the ledger is told as one fact through the outbox | [0143](../decisions/archive/0.19.0/0143-each-posted-entry-of-the-ledger-is-told-as-one-fact-through-the-outbox.md) |

## Next Steps

- [#357](https://github.com/chrysaor/jaypay-rs/issues/357), [#358](https://github.com/chrysaor/jaypay-rs/issues/358), [#359](https://github.com/chrysaor/jaypay-rs/issues/359) and [#453](https://github.com/chrysaor/jaypay-rs/issues/453): the ledger steps of 0.19.0.
- [#413](https://github.com/chrysaor/jaypay-rs/issues/413): the producers write the envelope.
- [#219](https://github.com/chrysaor/jaypay-rs/issues/219) and [#218](https://github.com/chrysaor/jaypay-rs/issues/218): the projection runner and the list of a member.
- [#457](https://github.com/chrysaor/jaypay-rs/issues/457) and [#465](https://github.com/chrysaor/jaypay-rs/issues/465): comparisons that read a whole table at every run.
- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): a restore that is drilled, with a check of the money after it.
