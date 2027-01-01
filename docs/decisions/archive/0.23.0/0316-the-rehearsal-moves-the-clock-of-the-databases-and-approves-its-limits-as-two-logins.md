# 0316. The rehearsal moves the clock of the databases and approves its limits as two logins

## Release

0.23.0

## Status

accepted

## Context

The batches of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) leave only after time has passed: a payout account waits two banking days, a batch leaves from 09:00 on a banking day, and only for payments approved before that day began. No batch is granted before two people approved a limit in the database, under the stop of every payout. A rehearsal in Compose that cannot pass these waits ends before the first batch, and one that runs on a weekend always fails.

The rehearsal runs the released images. Whatever lets it pass a wait must not be a way to pass the same wait in an environment that pays real merchants.

## Options

For the time:

1. An offset in an environment variable that the services add to their clock.
2. Rows written into the past: the designation, the day of approval.
3. `libfaketime`, or the clock of the container or of the host.
4. The moved clock of the Rust tests: functions `now()`, `statement_timestamp()` and `clock_timestamp()` in the schema `public` that add one interval, and a `search_path` of the database that finds them first.

For the limits:

1. The rehearsal writes the tables of the limits as the owner.
2. The rehearsal calls the two functions of [the runbook](../../../runbooks/payout-budget-limits.md#the-limits-of-a-batch) as two logins that it creates for the run.

## Decision

Option 4 for the time and option 2 for the limits.

- **One file holds the clock.** `backend/services/banking-service/tests/support/moved_clock.sql` is what `Clock` of the tests installs and what `scripts/stack/rehearsal/clock.py` installs. It is under `tests/`, so no image has it. No service, no chart, no value of an environment and no Compose file of the repository has a statement or a setting that moves time.
- **Only the owner of a database can install it.** It creates functions in `public` and changes the `search_path` of the database. In the database of money-service the rehearsal does so as `money_owner`, because the bootstrap and the migration of money-service refuse an object of another owner.
- **The three databases move by the same amount, and only forward.** banking, money and payment decide the day of a payout by the clock of their database. A database behind the clock of the services would make payment-service read every reconciliation as too old.
- **The clock moves between two reconciliations of the ledger**, under an exclusive lock of `ledger_reconciliation_run`, and the rehearsal then waits for a reconciliation that started after the move. A run that began before a move and ended after it would be past its deadline.
- **The limits are approved the way a person approves them.** Under the stop, one login asks for the total and the other approves it, then the same for the largest batch. The rehearsal also sends what has to be refused, and reads why: the largest batch before a total, and the approval by the login that asked.
- **The two logins have no password.** They sign in on the socket inside the container of PostgreSQL, get what the runbook names and nothing else, and are `NOLOGIN` without a grant when the step ends.
- **A script of the limits reads `public.moved_clock` first**, and the rehearsal refuses to send one that does not. In a database without the moved clock the first statement fails and nothing after it runs.
- **The rehearsal takes no address.** It has no argument for a URL, a project, a file of settings or a Docker host. It refuses to start when Docker is not on a local socket, when `DATABASE_URL`, `KUBECONFIG` or a variable that begins with `PG`, `AWS_` or `SMOKE_` is set, when a volume of the project `jaypay-rehearsal` exists already, or when a local port of the stack is taken. It removes only containers, networks and volumes that carry the name and the label of that project, each by its name.
- **The self-test breaks each of these once.** `scripts/stack/test_rehearsal.py` runs in `make verify STEPS=scripts`.

Option 1 for the time is a switch in the released code that skips a wait. Option 2 passes the two days and neither 09:00 nor a holiday, and edits rows that are the truth. Option 3 does not work with a static binary, or moves the clock of a shared machine. Writing the limits as the owner would skip the two checks the functions make.

## What we gave up

- The clock of the services stays the real one. The age of the evidence that payment-service reads before a run is measured with it, so a database that is ahead makes that one early check weaker. The ledger still decides with the clock of the database. Evidence that is too old is a case of the Rust tests.
- Between two runs for one merchant the rehearsal waits for the real seconds the services take, so a batch needs a minute or two and a whole run more than ten.
- The traffic generator of the stack keeps paying its own merchant, which was admitted before the closure and has no payout account. It waits as `ACCOUNT_NOT_REGISTERED` for the whole run, and the part of the cutover is what gives such a merchant an account.
- A database of the rehearsal cannot be used again. Its clock stays moved, so every run starts from nothing and removes its volumes.
- The list of bank holidays ends with 2027. A run late in December 2027 fails at the designation, as the product does.

## When to decide again

When the batches are the only way a merchant is paid and the switches are gone: the rehearsal loses the switches and stays as the smoke test on a moved clock. Earlier, if a service starts to decide a day by its own clock.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The rehearsal](../../../testing.md#the-rehearsal-of-the-payouts-by-batch-in-compose), [how to run it](../../../runbooks/compose-identity.md#rehearse-the-payouts-by-batch), [the limits](../../../runbooks/payout-budget-limits.md#the-limits-of-a-batch), [the order of the switches](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#the-order-of-the-switches)
- [0269](0269-rehearse-proven-service-identity-in-compose.md), [0244](0244-two-logins-for-a-payout-limit.md), [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md), [0315](0315-one-request-closes-the-old-payouts-at-the-ledger-first-and-only-under-the-stop.md)
