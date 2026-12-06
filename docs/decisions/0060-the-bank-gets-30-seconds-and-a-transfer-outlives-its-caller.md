# 0060. The bank gets 30 seconds, and a transfer outlives its caller

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

Decision [0053](0053-a-lease-on-the-row-lets-one-request-send-a-transfer.md) gave the bank 10 seconds to answer a transfer and the lease of the row 30 seconds, both constants. An answer that took longer than 10 seconds counted as no answer, and the transfer stayed `PENDING` with `asks` above 0: asked, answer unknown. Since [#256](https://github.com/chrysaor/jaypay-rs/issues/256), decision [0055](0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md), a remittance whose transfer has an unknown answer cannot be refunded by hand. [#274](https://github.com/chrysaor/jaypay-rs/issues/274) asked for a longer wait.

A caller inside JayPay waits 10 seconds for banking-service, `REQUEST_TIMEOUT` of `backend/libs/common/src/http_client.rs`. The test the issue asked for showed that banking-service dropped the call to the bank when its caller closed the connection, so an answer of the bank after those 10 seconds was not stored whatever banking-service was willing to wait.

## Options

Only one was recorded: the owner decided the values on 2026-12-06, and the issue said that a call dropped with its caller is fixed with them.

## Decision

- The bank gets 30 seconds. An answer that comes between 10 and 30 seconds then ends as known, `SUCCEEDED` or `FAILED`, not as asked with an unknown answer.
- The lease lasts 60 seconds, so that it outlasts the wait for the bank.
- Both are settings, `BANKING_BANK_ANSWER_SECONDS` and `BANKING_TRANSFER_LEASE_SECONDS`, whole seconds from 1 to 3600, with 30 and 60 when unset. Compose and every environment of `deploy/envs` set them. banking-service does not start when a value is not such a number or when the lease is not longer than the wait for the bank.
- A firm banking request, a charge and a rollback run in a task of their own, and the request of the caller waits for that task. When the caller closes the connection the task goes on: it waits for the bank and commits the answer to the `bank_transfer` row. The same request sent again answers the stored result, and the bank is not asked again.

## What we gave up

- A transfer whose process stopped is blocked from a repeat for up to 60 seconds, where it was 30.
- A process has to stall for longer than 30 seconds past the wait for the bank, where it was 20, before another request takes the lease while the first still runs.
- The caller still waits 10 seconds. For an answer of the bank after that it gets no answer and learns the result from the same request sent again. While the first request waits for the bank, a repeat waits up to 5 seconds and answers that the transfer is not confirmed.
- A task whose caller left is not waited for when banking-service shuts down. It ends as a process that stopped does, with a `PENDING` row and a lease.

## When to decide again

- When a real bank is called whose answer can take longer than 30 seconds.
- When something in the background settles `PENDING` transfers, as decision 0053 names.

## Links

- [#274](https://github.com/chrysaor/jaypay-rs/issues/274)
- [#256](https://github.com/chrysaor/jaypay-rs/issues/256)
- [#244](https://github.com/chrysaor/jaypay-rs/issues/244)
