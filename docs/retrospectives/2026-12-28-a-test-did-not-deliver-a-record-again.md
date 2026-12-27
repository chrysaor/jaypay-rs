# A test did not deliver a record again

## What happened

CI of [#1101](https://github.com/chrysaor/jaypay-rs/pull/1101) failed once in a test of event-flow-service that the PR did not touch: `records_each_step_once_and_sums_up_every_step_when_copies_and_steps_of_one_flow_arrive_together`. The same job passed when it ran again.

## Cause

The test hands 300 records to the service at once, and the service has 10 database connections. A record that gets no connection within 3 seconds is answered `Refused::Later`, which means that Kafka delivers it again. The test took that answer for a failure.

The log of CI does not say why the record was refused, so this is the likely cause and not a proven one. It is what a slow database does to the test: with 6 % of a CPU for its PostgreSQL the test failed each time, with the same assertion.

## Fix

The test delivers a record again when the answer is `Refused::Later`, as Kafka does. Another refusal still fails it, and so does a record that is not taken within a minute.

## Why the checks missed it

On a machine that is not busy the 300 records take less than two seconds, so no record waits 3 seconds for a connection.

## What changed so it is caught next time

With 6 % of a CPU the old test failed two times out of two and the new one passed two times out of two. A test that stands in for Kafka has to deliver again what Kafka delivers again.
