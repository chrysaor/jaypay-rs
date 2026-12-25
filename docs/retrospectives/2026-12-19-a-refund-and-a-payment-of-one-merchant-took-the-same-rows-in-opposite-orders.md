# A refund and a payment of one merchant took the same rows in opposite orders

## What happened

While [#488](https://github.com/chrysaor/jaypay-rs/issues/488) was worked on, the code showed that a refund of a payment and a payment of the same payer and merchant lock the wallet of the payer and the balance row of the merchant in opposite orders, [#680](https://github.com/chrysaor/jaypay-rs/issues/680). When they run at once, PostgreSQL ends one of them with a deadlock, the transaction changes nothing and the caller gets 503 `RECORD_BUSY`. Reading every lock for the issue found that an adjustment and the capture of a wallet hold that credits two merchants could deadlock the same way. The order came with the check of the holds on what a merchant is owed. How often it happened was not measured.

## Cause

The check that a refund or an adjustment does not take what a hold set aside locked each balance row it read by itself, at the place each command called it: a refund of a payment before it changed the wallet, an adjustment only for the rows it takes money from and before the rows it writes. The statements that write the rows lock them in order, so the check was the only place out of order. A row that did not exist yet was read as absent, which locks nothing, so a later insert of it could wait for another transaction too.

## Fix

The refund of a payment locks the wallet of its payer first. Before a refund or an adjustment checks the holds, one function takes every balance row the entry writes in the order of their account type and owner, and creates a missing one before it takes the next. The check reads what it took. Decision [0180](../decisions/archive/0.21.0/0180-money-service-takes-the-wallet-before-the-balance-rows-and-the-balance-rows-in-one-order.md) records the order. Six tests of `tests/lock_order.rs` of money-service failed before the change, the three that run commands at once with deadlocks PostgreSQL detected, and all passed six runs after it.

## Why the checks missed it

No test ran two commands over the same wallet and balance rows at once, and the tests of the locks held a row from outside and checked the answer, not the order a command takes its rows in. A deadlock needs two requests in one window of milliseconds, which the tests of a single request never open.

## What changed so it is caught next time

`tests/lock_order.rs` holds a row from outside and checks with `pg_blocking_pids` and `NOWAIT` which rows a waiting command holds, for the refund of a payment, an adjustment with and without a missing row, and an adjustment against a capture. It also runs payments and refunds of one payer and one merchant at once on two instances, with a lock wait of 30 seconds, so any 503 there is a deadlock. The table of lock orders in `docs/system-reference.md` names the balance rows.

## What an operator does with a cluster that ran the code

Nothing. A transaction PostgreSQL ended changed nothing, and its caller was told to send it again.
