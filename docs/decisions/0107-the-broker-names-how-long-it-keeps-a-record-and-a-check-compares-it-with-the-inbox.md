# 0107. The broker names how long it keeps a record, and a check compares it with the inbox

## Release

0.16.0 (unreleased)

## Status

accepted

## Context

Decision [0022](archive/0001-0050/0022-ended-sagas-and-handled-messages-are-kept-30-days.md) keeps a handled message 30 days and rests on the 7 days Kafka keeps a record, "its default, which no setting of the stack changes". Nothing held that: a setting could change it unseen, and no page listed what keeps a repeat from having its effect twice in each receiver.

[#414](https://github.com/chrysaor/jaypay-rs/issues/414) asks for that list, and that every receiver whose effect is money is safe against a repeat at any age, by a key of the domain that is never deleted or by a kept period longer than the retention of its topic, with a check where the inbox is the only guard.

## Decision

- Every receiver that moves money already refuses a repeat by a key of its own tables that is never deleted: `bank_transfer`, `wallet_change`, `remittance`, `payment` and the refunds. Nothing changes there.
- money-query-service, whose total is for reading, stays with the inbox of 30 days. The brokers now name their retention, `KAFKA_LOG_RETENTION_HOURS` 168, in `infra/docker/compose.yaml` and in `deploy/envs/local`, `dev` and `prod`.
- `scripts/verify/kept_periods.py`, run by the tests of `scripts/`, fails when one of those files names no retention, or when the longest of them is not shorter than `KEEP_HANDLED_RECHARGES`.
- `docs/message-guarantees.md` has the table of the receivers.

## What we gave up

- money-query-service is not safe by itself: a record that reaches it again after 30 days by another way than the broker is counted twice. The page names the two ways.
- A retention set for one topic at the broker, and not in these files, is not seen by the check.
- The check reads the constant from the source, so it has to change with the name of the constant.
