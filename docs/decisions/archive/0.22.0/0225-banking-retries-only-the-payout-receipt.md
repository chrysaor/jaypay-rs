# 0225. Banking retries only the payout receipt

## Release

0.22.0

## Status

proposed

## Context

An instance can stop after observing a payout or lose the answer after money-service has posted it. [0206](0206-recover-a-prepared-payout-without-repeating-permission-to-send.md) rules out another transfer.

## Options

- Send a receipt in memory. A crash can lose the only record of pending delivery.
- Record work with the observation and let another instance retry the original receipt.

## Decision

Use the second option. Bind the transaction number before the first request. Check the proof again on retry. A lease allows takeover and its generation fences late updates. Only an empty 200 from the direct ledger route acknowledges delivery. Never follow redirects. A conflict remains open. Keep delivery off in every environment.

## What we gave up

The ledger can commit before the sending instance sees a contradiction. The sender records the conflict for review and cannot undo that posting. The ledger must tolerate the same receipt more than once.

## When to decide again

Before enabling delivery, account for observations by older writers and verify the [stopped cutover](https://github.com/chrysaor/jaypay-rs/blob/v0.22.0/docs/runbooks/payout-sender-cutover.md).

## Links

- [#731](https://github.com/chrysaor/jaypay-rs/issues/731)
- [Receipt contract](https://github.com/chrysaor/jaypay-rs/blob/v0.22.0/docs/api-contract.md#post-ledgerpayoutsmovements)
