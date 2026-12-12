# A Kafka reader never took its partition back after a run of errors

## What happened

On 2026-12-12 the reader of event-flow-service in the local cluster read nothing for more than 30 minutes while the group held 15215 records it had not read, [#570](https://github.com/chrysaor/jaypay-rs/issues/570). The process ran and answered its health check. The single Kafka node had elected a new controller twice and missed its heartbeats, and the group coordinator had unloaded the group and loaded it again each time. After the last of these the group had no active member, and the reader logged nothing more.

## Cause

`read_the_topic` in `backend/libs/common/src/consumer.rs` waited `FIRST_RETRY`, half a second, after every error that `recv()` returned, so it took at most two errors a second from the queue of the client. While a broker cannot be reached, rdkafka queues an error for each failed connection, about four a second in the test below. The assignment of the next rejoin is queued behind them, and `post_rebalance` only runs when `recv()` reaches it. The queue grew faster than the reader took from it, so the assignment never reached the reader: librdkafka logged the group in the join state `wait-assign-call` until the test ended.

`stop_reading` sets `kafka_consumer_records_behind` of a partition given away to zero, so the metrics showed a reader that was behind by nothing.

## Fix

- The reader goes on to the next event after an error, and logs one warning in 10 seconds for each kind of error, with the number it left untold. rdkafka already waits between its own attempts to connect.
- `reads_again_after_kafka_restarted_and_loaded_the_group_again` stops the Kafka container twice and starts it again, then checks that another group reads the record written after the restarts and that the reader reads it too. With the wait it failed 8 of 8 runs, without it it passed 5 of 5.
- `kafka_consumer_partitions_read` counts the partitions the group gave an instance, an empty assignment included, and `KafkaGroupReadsNoPartition` fires when no instance of a service reads a partition of its topic for ten minutes.

## Why the checks missed it

The tests of the consumer stopped and started readers, and none stopped the broker under a reader that had a partition. A pause of the container longer than the session of the member, the first reproduction tried, failed only 1 of 18 runs, because Kafka answered nothing while it was paused and queued no errors. No alert watched for a group that reads nothing.

## What changed so it is caught next time

The restart test runs in `make verify` with the other tests of the consumer, and the alert is tested by `promtool` in `alerts.test.yml`. A seek that the loop retries while Kafka cannot be reached can still hold it, [#576](https://github.com/chrysaor/jaypay-rs/issues/576). The reader of a partition still waits half a second after an error of its own queue, which holds only the fetch errors of that partition, and no rebalance event.

## What an operator does with a cluster that ran the code

Restart each service whose reader logged `AllBrokersDown` or `BrokerTransportFailure` and then nothing: the group then gives it its partitions, and it reads from the offsets the group committed. Since 0.17.0 every service with a Kafka reader can be left in this state by a broker that restarted.
