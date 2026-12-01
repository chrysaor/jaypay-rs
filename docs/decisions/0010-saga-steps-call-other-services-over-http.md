# 0010. The steps of a saga call other services over HTTP

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

In the Java version 0.9.0 the top-up saga of money-service sends its steps to other services as Axon commands through Axon Server: `CheckMembershipCommand` to membership-service, and `CheckRegisteredBankAccountCommand`, `RequestFirmBankingCommand` and `RollbackFirmBankingRequestCommand` to banking-service, which answer with events. The Rust version has no Axon, so [#51](https://github.com/chrysaor/jaypay-rs/issues/51), which writes banking-service in Rust, has to say how a step reaches the service that carries it out. banking-service already keeps one `bank_transfer` row for each request id, `recharge-<id>` for the charge of a top-up and `recharge-<id>-refund` for its refund, so a transfer sent again under the same id moves the money once.

## Options

- A step calls the other service over HTTP and reads the outcome from the answer.
- A step sends a command to the other service over Kafka, and the other service sends the outcome back on a reply topic, which the saga matches to the step by a correlation key.

## Decision

A step of a saga calls the other service over HTTP. The bank transfers are idempotent by their request id, so a step whose call got no answer can send the same call again without moving the money twice. The saga needs no reply topic and no correlation key, which keeps it simple. The owner was shown both options in a design document that recommended this one, raised no objection, and had asked that a decision without an answer goes ahead with the recommended option.

banking-service answers the three steps of the top-up saga over internal endpoints that the gateway does not route: `POST /banking/info` for the account check, which answers what `CheckRegisteredBankAccountCommand` checked, `POST /banking/firmbanking/recharge` for the charge and `POST /banking/firmbanking/recharge/rollback` for the refund. They keep the request ids and the outcomes of the commands: the charge answers `status` `0`, `1` or `2` as `RequestFirmBankingFinishedEvent` did, and the rollback answers `FINISHED`, `UNCONFIRMED` or `REFUSED` for the three events of the rollback. membership-service already answers the member check through `GET /memberships/{membershipId}`.

## What we gave up

- banking-service in Rust sends no flow steps. The saga that calls it reports `BANK_ACCOUNT_CHECKED`, `BANK_CHARGED` and `CHARGE_ROLLED_BACK` itself.
- An account that the Rust version registers has no Axon aggregate, so the Java saga cannot check it with `CheckRegisteredBankAccountCommand` if the stack goes back to the Java images of banking-service and money-service.

## When to decide again

When a step has to call a service whose operation cannot be repeated safely under the same request id.

## Links

- Issue [#51](https://github.com/chrysaor/jaypay-rs/issues/51)
- `MoneyRechargeSaga` of [the Java version 0.9.0](https://github.com/chrysaor/JayPay/blob/v0.9.0/backend/services/money-service/src/main/java/com/jaypay/money/adapter/in/axon/MoneyRechargeSaga.java)
