# 0035. A wallet records an event for each reason its balance changes

## Release

0.13.0 (unreleased)

## Status

accepted

## Context

Decision [0034](0034-state-is-event-sourced-on-a-store-of-our-own.md) makes the wallet the first state that is event sourced, in two steps: [#158](https://github.com/chrysaor/jaypay-rs/issues/158) records the events next to the `wallet` row, and [#159](https://github.com/chrysaor/jaypay-rs/issues/159) makes them the source. The events written now are kept for good, so their names and fields had to be chosen before the first one was written.

Wallets exist that have a balance and no events: every wallet filled before 0.13.0. During a rolling update a pod of 0.12.0 also changes balances without writing an event.

## Options

For the events:

- Two events, an increase and a decrease, with the reason as a field.
- One event name for each reason a balance changes.

For the wallets without events:

- A migration that writes an opening event for every wallet.
- An event that imports the balance into the stream, written by the service right before the event of the next change, whenever the balance is not the one the last event left.

## Decision

The owner chose one event name for each reason, and accepted the recommendation for the rest.

- The stream is `wallet` / the member number. The events are `wallet-opened`, `wallet-charged-from-bank`, `wallet-topped-up`, `wallet-remittance-received`, `wallet-refunded`, `wallet-withdrawn`, `wallet-transferred-to-bank`, `wallet-paid` and `wallet-balance-imported`. [docs/services.md](../services.md) holds the table.
- An event holds the request id and the amount, and what its reason adds: the merchant of a payment, the request a refund gives back. It holds no balance after the change and nothing about the member.
- A change that is refused writes no event.
- `wallet-balance-imported` holds the balance before a change. The service writes it before the event of the change when `wallet.recorded_balance`, the balance the last event left, is null or is not the balance. That covers the wallets filled before 0.13.0 and a change by a pod of an earlier release, without a migration that writes events.
- The id of an event is computed from its name and its request id, so a request that is in the stream cannot change the wallet again.
- The names belong to money-service. `durably-events` knows a name as text and a payload as JSON.

## What we gave up

- With an event for each reason, a new reason is a new event name, and every reader of the stream has to learn it.
- A change that happens without an event is found only at the next change of the wallet, and the stream then says that the balance was imported, not why it moved.
- The balance is written twice, in `balance` and in `recorded_balance`.

## When to decide again

- With [#159](https://github.com/chrysaor/jaypay-rs/issues/159), when the events become the source: `recorded_balance` and `wallet-balance-imported` for new changes are then no longer needed.

## Links

- Issues [#158](https://github.com/chrysaor/jaypay-rs/issues/158), [#159](https://github.com/chrysaor/jaypay-rs/issues/159)
- Decisions [0034](0034-state-is-event-sourced-on-a-store-of-our-own.md)
