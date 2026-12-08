# 0085. A saga drops a repeated message id for its kind, not for its instance

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

`deliver` of `durably-saga` records each message id in `durably_inbox` under the consumer `durably-saga:<KIND>`. A message id that one instance received is therefore a duplicate for every other instance of the same kind, while the README said "a message id that the instance received before". [#273](https://github.com/chrysaor/jaypay-rs/issues/273) asked to decide whether the scope is the kind or the instance.

## Options

- The kind: keep the consumer name, and say in the README, the documentation of `deliver`, `GUARANTEES.md` and `LIMITS.md` that a message id must be unique over all instances of a kind, with a test.
- The instance: put the instance id into the consumer name.

## Decision

The kind. `deliver` keeps one record of a message id for each kind of saga. The test `a_message_id_is_one_message_for_every_instance_of_a_kind` delivers one id to two instances of a kind and to an instance of another kind: the second instance of the kind answers `Delivery::Duplicate` and stays unstarted, the other kind starts.

The records that every database already holds are kept under the kind, and `forget_ended` deletes them by that consumer name. A consumer name for each instance would make the records written before it first messages again and would need `forget_ended` to find the records of each instance.

## What we gave up

A sender that gives one id to a message meant for several instances of a kind moves only the first of them. Each message needs its own id, such as the one `durably_outbox::publish` returns.

## When to decide again

When a saga has to receive one message for several of its instances.

## Links

- [#273](https://github.com/chrysaor/jaypay-rs/issues/273)
