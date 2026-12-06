# 0053. A lease on the row lets one request send a transfer to the bank

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

banking-service sent a transfer to the bank inside the transaction that inserted its `bank_transfer` row, and the row lock of that transaction, `SELECT ... FOR UPDATE`, was what made concurrent copies of a request send once. A request that stopped after the bank accepted the transfer rolled the row back, so banking-service held nothing about a transfer that moved money. [#244](https://github.com/chrysaor/jaypay-rs/issues/244) asked that the `PENDING` row is committed before the bank is called and that the answer settles it in a second transaction, and that concurrent copies still send once without a transaction, and a connection of the pool, held open across the bank call. Without the transaction the row lock is gone, so something else has to let one request send.

## Options

- A lease on the row: a mark that a request is sending, with the time it ends, taken by a conditional `UPDATE`, as the outbox of `durably-outbox` takes a message.
- A session-level advisory lock on the request id, held while the bank is called.

## Decision

- The row has the column `sending_until`. A request takes the lease with one `UPDATE` that sets it 60 seconds ahead, 30 until decision [0060](0060-the-bank-gets-30-seconds-and-a-transfer-outlives-its-caller.md), only while the row is `PENDING` and the column is empty or past, and only the request whose `UPDATE` changed the row calls the bank. The insert of the row, the lease and the answer are each committed on their own, and nothing is held in the database during the call.
- The same `UPDATE` writes that the bank is being asked: `asked_at`, the time of the last ask, and `asks`, how often a request took the lease to ask. Neither is cleared by an answer or by giving the lease back, so a `PENDING` row with `asks` 0 was never sent to the bank, and for one with `asks` above 0 a request set out to ask the bank and the answer is not known. The principle that a row says what was not processed asked for that.
- The lease was chosen over the advisory lock because the lock lives in a session: it keeps a connection of the pool for as long as the bank takes, which is one of the two things the issue wanted gone, and it leaves nothing in the row that says a transfer was being sent.
- The lease ends by time, so a stopped request does not hold a transfer for ever, and the same request sent again after it asks the bank under the same id. That keeps the contract that a transfer without an answer is asked again by sending the same request.
- The call to the bank is given 30 seconds, 10 until decision 0060, less than the lease, so a request that still runs has stopped calling before another can take the lease. A bank that takes longer counts as no answer.
- A copy that finds the lease taken looks again every 50 ms for up to 5 seconds, then answers that the transfer is not confirmed. A request that got no answer from the bank gives the lease back at once, and only if the lease is still the one it took.
- A rollback records the charge id as cancelled and sends the refund the same way, each transfer with its own row and lease. A charge that another request is still sending answers the rollback `UNCONFIRMED`, as a charge the bank does not answer does.

## What we gave up

- `asks` is written before the bank is called, so it also counts a request that stopped before it reached the bank. It says that the bank may have been asked.
- A transfer whose request stopped cannot be asked again until the lease ends, up to 60 seconds since decision 0060 and 30 before it. With the row lock the next request could ask at once.
- A copy waits by reading the row again, up to 100 short queries in 5 seconds, where the row lock made it wait in the database for nothing.
- The times of the lease, the wait for the bank and the wait of a copy have to stay in that order. The first two are settings since decision 0060, and banking-service does not start with a lease that is not longer than the wait for the bank. The wait of a copy is a constant. The lease and its end are read from the clock of the database.
- The bank is still asked twice under one id when a request stops between the answer and its commit, or when a process stalls past the lease. Only the bank's deduplication by request id covers that.

## When to decide again

- When a real bank is called whose answer can take longer than 10 seconds. Decision 0060 gave the bank 30 seconds.
- When something in the background settles `PENDING` transfers, which would take the same lease.

## Links

- [#244](https://github.com/chrysaor/jaypay-rs/issues/244)
- [#274](https://github.com/chrysaor/jaypay-rs/issues/274)
- [#209](https://github.com/chrysaor/jaypay-rs/issues/209)
- [#236](https://github.com/chrysaor/jaypay-rs/issues/236)
