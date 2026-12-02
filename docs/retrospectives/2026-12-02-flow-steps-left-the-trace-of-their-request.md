# The flow steps of the Rust services left the trace of their request

## What happened

The first `make smoke` on a stack where every service runs its Rust image failed with `the Kafka trace does not span money-service,event-flow-service`. The trace of a top-up held banking-service, membership-service and money-service, and no span of event-flow-service. The steps themselves arrived: the flow of the top-up was recorded. Only the trace ended at Kafka.

## Cause

`Producer` in `common` wrote every record with no headers, so a record carried no `traceparent`, and the consumer of event-flow-service started a new trace for it. `FlowEvents::publish` hands the step to a task that sends it later, and that task runs outside the span of the request, so the trace had to be taken when the step was published, and it was not.

payment-service and remittance-service have published their steps this way since they were written.

## Why the checks missed it

`make smoke` asks for the trace of one path only, the top-up through money-service, and until this change money-service ran the Java 0.9.0 image, whose producer writes the header. The tests of `common` checked the key, the value and the partition of a record, and the test of the consumer wrote the header by hand. No test looked at the headers of a record that `Producer` wrote.

## Fix

- `Producer::send` takes the trace to carry and writes it into the headers of the record.
- `FlowEvents::publish` takes the trace of the span it is called in and hands it over with the step.
- The transport of money-service that sends `jaypay.wallet.recharged` passes the trace of the span it runs in.

## What changed so it is caught next time

- `sends_a_step_with_the_trace_it_was_published_in` in `common/tests/flow.rs` publishes a step inside a span and reads the `traceparent` of the record from Kafka, and the test of `Producer` checks the header it was given.
- `make smoke` now runs the top-up through the Rust money-service, so its Kafka trace check covers the Rust producer.
- Not covered: `make smoke` does not ask for the trace of a payment or a remittance through event-flow-service.
