# banking-service kept no row of a transfer whose request stopped after the bank was asked

## What happened

The Toxiproxy tests of [#209](https://github.com/chrysaor/jaypay-rs/issues/209) held the bank until money-service timed out. banking-service then had no `bank_transfer` row of the charge, and the repeat of the step asked the bank a second time under the same request id. The end state was right only because the bank deduplicates by request id. Nothing in production data was affected: the bank is a fake one.

## Cause

`BankingService::transfer` and `reverse` opened a transaction, inserted the row as `PENDING`, locked it with `SELECT ... FOR UPDATE`, called the bank and committed after the answer. The row lock of the open transaction was what made concurrent copies send once, so the bank call sat inside the transaction. A request that stopped before the commit, because the process ended or because the caller closed the connection and the handler was dropped, rolled the insert back. The firm banking request, the charge of a top-up and both transfers of a rollback all went through that one path.

## Fix

The row is inserted and committed before the bank is asked, a lease in the new column `sending_until` replaces the row lock, and the answer is committed on its own, decision [0053](../decisions/archive/0051-0100/0053-a-lease-on-the-row-lets-one-request-send-a-transfer.md). `tests/interrupted.rs` holds the bank, drops the caller and reads the row. Before the change its first test failed with `left: None`, `right: Some("PENDING jaypay-company 123-333-9999 KB bank 561 3000")`.

## Why the checks missed it

Every test of banking-service let its request finish, so each read the table after the commit. The tests of concurrent copies checked that the bank was asked once, which the row lock gave, and none looked at the table while the bank was still answering. `docs/services.md` said that the first request stores a row as `PENDING`, which read as if the row were kept, and nobody compared that sentence with where the commit was.

## What changed so it is caught next time

- `tests/interrupted.rs` reads the row while the bank is held and after the caller left, for a firm banking request, a charge and the refund of a rollback.
- `tests/failpoints.rs` stops the process before the bank call, between the answer and its commit, and after the commit, and checks the row and the repeat for the same three.
- Not done: the other services were not searched for a call to another service inside an open transaction. That search belongs to the review of [#236](https://github.com/chrysaor/jaypay-rs/issues/236).

## What an operator does with a cluster that ran the code

Nothing. A transfer that lost its row is one whose caller did not get an answer, and the caller sends it again under the same id, which stores the row.
