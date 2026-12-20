# Rules for a review in backend

[CLAUDE.md](../CLAUDE.md) holds the code rules, and the root [AGENTS.md](../AGENTS.md) the rules of every review.

## Assumptions of a review

A review works under these assumptions. Do not report a path that goes wrong only when one of them does not hold.

- A row that the service only inserts does not change once it is written: the journal, `ledger_entry` and `ledger_line`, and the checkpoint of the bank balance, `bank_balance_checkpoint`. A person or the owner role that updates or deletes such a row by hand is outside the review, and [limitations](../docs/limitations.md#money-service) says what that leaves until [#679](https://github.com/chrysaor/jaypay-rs/issues/679) lets the service only insert into those tables. Report code of the service that updates or deletes one.

## Code Review Rules

### Ledger balance

- The lines of every entry add up to 0, and an entry is checked before it is stored.
- A balance and the entry behind it change in one transaction. A balance that moves without an entry is a bug. The exception is the reserved amount of a hold, which has no entry until its capture.
- A debit takes only the balance less what open holds set aside.
- Amounts are integers. Report a float, an unchecked addition that can overflow and a cast that can cut an amount.

### Double payment and idempotency

- Every command that moves money carries an identity chosen before the first attempt, and a repeat uses the same one.
- A repeat answers the result of the first and changes nothing. The same identity with another member, direction or amount is refused.
- A unique constraint or a claimed row decides who is first, not a read followed by a write.
- A call without an answer is unknown, not failed. Report code that takes a timeout as a refusal. Safe path: ask for the recorded result, or repeat under the same identity.

### Saga and compensation

- Each step that moves money has a compensation or a documented reason why it has none.
- A compensation is idempotent, gives back exactly what its step took, and is safe when the step never ran or lands after the compensation.
- A saga that can go neither forward nor back leaves a record that an operator finds. Report a path that ends only in a log line.

### Outbox and events

- An event that must not be lost is written in the transaction of the change it tells. Report one that is sent to Kafka directly or written after the commit. The flow steps of the Event flow page may be lost by design, see [message guarantees](../docs/message-guarantees.md).
- Delivery is at least once. A reader refuses a second copy by its inbox or a unique key, in the transaction of its own change, and moves its offset only with or after that.
- A record that a reader cannot take is parked, not skipped.

### PostgreSQL concurrency

- A decision based on a row holds that row with `FOR UPDATE`, or is part of the condition of the `UPDATE`. Report a check and a write that another transaction can come between.
- Transactions that lock the same rows take them in the same order. Report a new lock order, because nothing in the gate checks it.
- No call to another service runs while a transaction is open.
- A worker that picks rows works with several instances, by `SKIP LOCKED`, a lease or an advisory lock.
- The previous release runs on the schema that a migration leaves, see [schema changes](../CONTRIBUTING.md#schema-changes). Report a migration that holds a lock on a large table while it reads or rewrites it.

### Panics and errors in Rust

- Input, an answer of another service, a row of the database and a configuration value never cause a panic. Report `unwrap`, `expect`, `panic!`, indexing and slicing that one of them can reach. Tests may panic, and so may an invariant that the code itself holds and the message of `expect` names.
- An error is returned or recorded, not dropped. Report `let _ =`, `.ok()` and a default value that hide a failure on a path that moves money.
- An error keeps the difference between refused, failed and unknown, because the caller decides by it whether to repeat or compensate.
- A spawned task that ends with an error or a panic does not go unseen.
