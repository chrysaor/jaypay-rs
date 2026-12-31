# 0303. A transfer of the old sender is proved by the record and the bank after the closure

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) hands a payout of the old sender to the batches only when every attempt was proved not sent. payment-service keeps what it was told about an attempt. The third plan of the cutover, approved by the owner on 2026-12-31, asks for more: that the bank has no record counts as evidence only after the closure, and only when every known request id was read successfully.

banking-service already answers for a request id with `POST /banking/firmbanking/inquire`. That route is not a read: it cancels a transfer the bank never received and writes the answer on the row. A transfer that is `PENDING` can move money while it is cancelled, so the cutover must not ask through it.

## Options

1. Use the inquiry.
2. Let payment-service read the tables of banking-service.
3. A route of banking-service that reads its own record and asks the bank, and writes nothing.

## Decision

Option 3, `GET /banking/old-payout-sender/transfers`.

- It reads whether the old sender is closed and the rows of the request ids in one snapshot, and asks the bank after that. Once the closure is read, no booking of the old sender can follow, [0299](0299-the-old-payout-sender-is-closed-where-the-bank-is-written.md), so what the bank says afterwards is not older than the record.
- `OldTransferProof::of` in the domain decides from three facts: closed or not, the status of the row or its absence, and the answer of the bank or its absence.
- `NOT_SENT` needs all of: the closure, a row that is `FAILED`, `CANCELLED` or missing, and a bank that never received the transfer, cancelled it, or refused it without moving money.
- `MOVED` needs a row that says so and a bank that says so. It does not need the closure, because money that moved does not come back by itself.
- Everything else is `NOTHING`. A bank that accepted a transfer and has not moved the money yet proves nothing, because it may still move it. A record and a bank that disagree prove nothing, and a person compares them with the statement.
- A request id that does not start with `settlement-` is refused, so the route says nothing about a batch, a remittance or a top-up.

Option 1 changes state while it asks. Option 2 crosses the boundary of a service and still lacks the bank.

## What we gave up

- The bank is asked for one request id after another, up to 100 in a request, each with the time limit of an answer of the bank. A caller with many attempts asks in pages.
- With the simulated bank the booking and the closure share one database and one lock. A real bank is outside that lock: a transfer on its way to the bank at the closure could still arrive. The plan names this as a risk that stays until the real bank is connected.

## When to decide again

When a real bank is connected, or when the old sender and its tables are removed.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The route](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#get-bankingold-payout-sendertransfers), [the states](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/flow-states.md#the-closure-of-the-old-payout-sender), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#what-a-transfer-of-the-old-sender-proves)
