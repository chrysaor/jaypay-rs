# 0115. A notice of a top-up that Kafka never takes is set aside and sent again with its first id

## Release

0.17.0

## Status

accepted

## Context

After money-service credited a top-up it writes a `wallet-recharged` message to `outlast_outbox`, and a dispatcher sends it to `jaypay.wallet.recharged`. The messages of one member go in order, so a message that Kafka never takes, because of its size, its topic or a bug in it, holds back every later top-up of that member. It was listed as late work and raised `OutboxMessageWaits`, but no action existed: cancelling it would lose the only notice of the top-up. [#427](https://github.com/chrysaor/jaypay-rs/issues/427) asks for an action that does not lose the fact and for a rule about the order.

## Options

- Leave the message until the cause is fixed, so the member's later top-ups wait with it.
- Cancel the message and send nothing.
- Move the message aside with a reason, let the later ones go, and send it later.

## Decision

- A message that can never be sent means that the top-up is credited and the other services do not know of it yet. The balance is not touched.
- An operator sets the message aside, with a reason. Its payload moves to `wallet_recharged_set_aside` in the transaction that deletes it from the outbox and records the action in `review_action`.
- An operator sends it again, with a reason. It is published to the outbox again and carries the id it was first published with, so a reader whose inbox holds that id, because an earlier send did reach Kafka, drops the repeat.
- A reader may get a later top-up of a member before the one that was set aside. money-query-service adds each top-up to the total of a region and does not depend on their order. `rechargedAt` still tells when the top-up was credited.
- A message that is set aside is listed by `GET /money/late-work` and on the Reviews page until it is sent again, counted by `jaypay_wallet_recharged_set_aside`, and raises `WalletRechargedSetAside` after an hour.
- Only `wallet-recharged` is set aside. A call of a top-up is cancelled, decision [0061](archive/0051-0100/0061-a-deadline-of-a-top-up-fails-after-ten-attempts-and-a-person-acts-on-late-work.md).

## What we gave up

- The order of the top-ups of one member on the topic. A reader that needs it has to sort by `rechargedAt`.
- A message whose payload cannot be read is not set aside. It needs a fix of the row.
- The release before, started again on this schema, sends a message that was sent again with a new id, so a reader that got the first send counts it twice.
- Nothing sends a message that is set aside by itself. A person has to.

## When to decide again

- When a reader of `jaypay.wallet.recharged` depends on the order within a member.
- When the ledger publishes its entries as facts, [#359](https://github.com/chrysaor/jaypay-rs/issues/359), which replaces this message.

## Links

- [#427](https://github.com/chrysaor/jaypay-rs/issues/427)
- [#236](https://github.com/chrysaor/jaypay-rs/issues/236)
