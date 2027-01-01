# The outbox worker and Debezium

For [#417](https://github.com/chrysaor/jaypay-rs/issues/417), the practical choice is **who moves a committed event to Kafka**. Keep the transaction that records the event in either design. A change to a balance alone cannot tell a reader which business action happened or which event ID to remember.

## What would move

Consider one posted ledger entry. The [publisher](../backend/services/money-service/src/adapter/facts.rs) records a message of kind `ledger-entry-posted` and keeps its ID in `ledger_fact` in the posting transaction. A rollback leaves neither. The transport builds the versioned `ledger.entry-posted` envelope, uses the entry key as the Kafka key and sends it to `jaypay.ledger.entries`. The [ledger tests](../backend/services/money-service/tests/ledger_facts.rs) cover the ID, payload, refused entries and recovery after Kafka was unavailable.

| Question | Current Outlast worker | Debezium proposal |
| --- | --- | --- |
| Where does work wait? | In `outlast_outbox`. A dispatcher leases a message, sends it and deletes it after success. The ID in `ledger_fact` survives. | In an insert-only event stream captured from the PostgreSQL write-ahead log (WAL). A logical slot retains the required log while Kafka Connect records the connector position. |
| What orders events? | A pending earlier row blocks later rows of its Outlast key. Different keys run concurrently. The ledger uses a key per entry. | A PostgreSQL connector reads committed changes from one database. Mapping each event to the existing Kafka key preserves the partition choice for a fixed partition count. Parallel consumers still need their own ordering rules. |
| What adds delay? | Time until a claim, available dispatch slots, Kafka acknowledgement and any retry. | Decoding, connector queues, batching, the broker and any accumulated replication lag. A healthy stream can avoid polling for new rows. |
| What does it cost? | Existing service processes, pool capacity, claim and completion writes, indexes and vacuum. Failed sends add more writes. | Connector workers, Kafka Connect state topics, replication connections, decoding CPU, retained WAL, monitoring, failover tests and event table cleanup. A separate stream still costs an insert. |

The repository [pins Outlast](../backend/Cargo.lock). In 0.7.3 the dispatcher defaults to a 60-second lease, a 100 ms poll interval and retry delays from one to 60 seconds. The [money service](../backend/services/money-service/src/lib.rs) sets concurrency to 16 per dispatcher. These are configuration values, not measured delivery times. Two instances can work different entries for the same account at once. Neither the entry key nor `postedAt` establishes account order. See [message guarantees](message-guarantees.md).

The [Debezium PostgreSQL connector](https://debezium.io/documentation/reference/stable/connectors/postgresql.html) can use `pgoutput`. The [outbox event router](https://debezium.io/documentation/reference/stable/transformations/outbox-event-router.html) expects event inserts. Raw capture of the worker table would include lease updates, retry state and deletes. The router warns on updates by default and filters deletes. Without a mapping it would miss the conversion from the stored payload to the public envelope. For a trial, restrict the publication to a dedicated table of immutable event inserts. Preserve the original ID, type, version, time, subject, payload, topic and partition key. Check the serialized bytes at the consumer. Exclude arbitrary business tables, retry errors and operator data.

## Failure and recovery

| Sequence | Worker | Connector |
| --- | --- | --- |
| Kafka accepts a record, then the sender crashes | The row can be sent again after lease expiry. Its previous owner cannot complete a newer claim with a stale lease token. | A crash before saving the source offset can replay a delivered change. Slot progress can also go backwards after a database crash. |
| Kafka stays down | Transactions can still commit while the database has capacity. The backlog grows. Inspect the oldest pending message and retry errors. | Connector queues fill and the slot can hold back WAL recycling. Estimate the storage runway from retained bytes and the rate of WAL generation across the database system. |
| PostgreSQL is unreachable | New writes and claims stop. A send already in flight might succeed without being recorded. | Streaming stops. Already buffered records might still arrive. Before resuming, verify the writer, slot, offset and the availability of the required WAL. |
| A bad event cannot be converted | Its key waits while unrelated keys may progress. Repair the cause and retry the same ID. | Stopping the task can delay the whole stream. Skipping a record would leave a gap. Preserve the failed ID and reconcile before resuming. |

Both paths need duplicate protection in the transaction of the receiving effect. Test a late duplicate after a second sender has taken over. Count distinct IDs and compare the applied facts to the source. A matching total alone can hide one missing fact and one duplicate. Replaying beyond a receiver's deduplication window requires a reconciliation plan.

A slot is a retention obligation even when its reader is offline. [PostgreSQL logical decoding](https://www.postgresql.org/docs/18/logicaldecoding-explanation.html) describes replay and retained resources. A [WAL retention limit](https://www.postgresql.org/docs/18/runtime-config-replication.html) can leave a lagging slot unable to resume. For example, at a constant 5 MiB/s a two-hour stall generates about 35 GiB of WAL. This is a sizing example. Measure actual retained bytes, usable storage and write rates before setting an alarm. If the needed log is gone, stop the cutover and recover from a complete retained event source. A snapshot of a drained outbox cannot recover deleted events.

## Managed PostgreSQL

The [Aurora module](../infra/terraform/modules/database/main.tf) configures a cluster parameter group without enabling logical replication. [Aurora PostgreSQL setup](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/AuroraPostgreSQL.Replication.Logical.Configure.html) requires privileged configuration, including `rds.logical_replication`, capacity for senders, slots and workers, and a writer reboot. Before a trial, confirm the exact engine version and supported parameters, limit connector access to the approved publication and tables, and rehearse failover and restore. A working connection to the new writer alone does not prove continuity of the slot.

## When to reconsider

Use the existing worker as the baseline. First measure whether claim traffic or delivery delay actually limits the service. The five-minute `OutboxMessageWaits` threshold is an operational alarm, not a latency target. There is no paired benchmark here.

1. Agree on the delivery objective, recovery window and cost ceiling. On an isolated copy, use identical event IDs, input rates, payload sizes and partition counts. Send the connector output only to a comparison topic with no business effects.
2. Record commit-to-consumer p50, p95 and p99 latency, sustained events per second, database CPU and I/O, worker resources, retained bytes and time to drain after a broker outage. Include idle time, peak load, restarts, writer failover and a stopped connector. Compare monthly compute and storage at measured use, including support time.
3. Require no missing IDs, changed payloads or duplicate effects. Verify the first and last IDs across snapshot and streaming, and bound the recovery time before event cleanup. Test stopping the connector and returning to the worker at a reconciled boundary. Keep one publisher for the business topic throughout.

## Recommendation

Keep Outlast. Consider moving ledger facts only if the worker misses an agreed target and the isolated comparison shows a material gain within the recovery and cost limits. Keep HTTP saga steps, payment webhook work, top-up projections and best-effort flow events on their existing paths. Replacing the ledger relay would not replace those delivery mechanisms. The owner can decide on a migration after that evidence is available.
