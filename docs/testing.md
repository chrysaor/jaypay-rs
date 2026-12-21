# Testing

What each fault is answered with, and the test that shows it. The sections below the table describe the larger test files. A row says `partly` when a test covers the fault for some flows only, `planned` when an issue holds the test, and `no` when nothing tests it.

## Fault, guarantee, evidence

| Fault | Guarantee | Evidence | Covered |
| --- | --- | --- | --- |
| A process dies between two writes or around a call to another service | The flow ends as it would have, with each move of money applied once | `tests/failpoints.rs` of money-service, remittance-service, payment-service and banking-service | yes |
| Requests, repeats and background rounds arrive in any order | The balances, the ledger and the stand-in books agree after every case | `tests/orders_of_events.rs` of money-service, remittance-service and payment-service | yes |
| The same request is sent again, also at the same moment | One row, one move of money, the first answer again | `tests/repeated_requests.rs` of money-service, `tests/first_request.rs` of remittance-service and payment-service, `tests/order_ids.rs` of payment-service | yes |
| A caller leaves before the bank answers | The answer of the bank is on the row and the bank is asked once | `tests/interrupted.rs` of banking-service | yes |
| The process of money-service dies after a command is committed and before it answers | The caller asks by the scope and business id and gets the result that was posted, and only for its own commands | `tests/command_inquiry.rs` of money-service | yes |
| Kafka is unreachable while the ledger posts entries | Commands are posted and answered, each posted entry keeps one fact under the id it is sent with, and the facts arrive once Kafka is back | `tests/ledger_facts.rs` of money-service | yes |
| The network loses, delays or resets the answer of a charge at the bank | The charge is sent again and credits the wallet once, or is refunded once | `tests/network_faults.rs` of money-service | yes |
| wallet-service loses the answer of a step of a top-up on the ledger, sends a step the top-up does not follow, or reuses its requestId, and another service sends a step | A step sent again answers what the ledger did before without moving money again, a void refuses a late credit, other content and other callers are refused, an unknown top-up is not created by a step that needs one, a top-up another flow recorded, also after its saga row is deleted, is refused and another flow refuses a top-up the steps opened, money the bank moved is recorded without asking for the member, and a refused charge held through the route waits for review that only a person settles | `tests/top_up_routes.rs` of money-service | yes |
| The fact of a credit, a hold or a release of a top-up reaches wallet-service from `jaypay.ledger.entries` before, after or instead of the answer of the ledger, twice, at once on two readers, or with another amount or member, and entries of other flows arrive | The top-up moves once by whichever comes first, `WALLET_INCREASED` is told once, every event id is kept in the inbox, an entry of another flow, a fact the stage does not wait for and a fact of another order move nothing, and a parked record is taken again by its route | `tests/top_up_saga.rs` and `tests/shapes.rs` of wallet-service | yes |
| A hold is opened, captured, released and expired at the same moment as debits, also by several instances | The wallet never loses more than it has, each hold ends once, and a hold that cannot be expired stays open, is counted and does not stop the holds after it | `tests/holds.rs` of money-service | yes |
| A staff member releases a hold and counts what a wallet reserves again, at the same moment as holds are opened and released | The reason is required and recorded, the second attempt changes nothing, and the wallet reserves what its open holds set aside | `tests/hold_staff_actions.rs` of money-service | yes |
| A hold on what a merchant is owed, with a payout, a refund, the expiry, a release by staff, a recount and many holds at the same moment as a payout | A payout or a refund takes only what no open hold set aside, the hold is never captured, and the row reserves what its open holds set aside | `tests/merchant_holds.rs` of money-service | yes |
| The code builds an entry that cannot be posted, in a request and in a step of the recharge | The request answers 500 `ENTRY_NOT_POSTABLE`, nothing is recorded, and `entry_not_posted` keeps the entry, the reason, where it was met and how often | `tests/entry_not_posted.rs` of money-service | yes |
| A change answered 500 `ENTRY_NOT_POSTABLE`, then voided, and the defect fixed before the same request comes again | The request answers status 4 and moves nothing, and a change applied before its void makes the void answer `APPLIED` | `tests/entry_not_posted.rs` of money-service | yes |
| The ledger answers a debit, a credit, a refund or a payout with 500 `ENTRY_NOT_POSTABLE` | A debit or a credit is voided and ends as the void answers, once, and a refund or a payout is not sent again by itself and waits for a person to ask again or settle again | `tests/payments.rs`, `tests/refunds.rs` and `tests/payout_states.rs` of payment-service, `tests/entry_not_posted.rs` of remittance-service | yes |
| A refund answered `ENTRY_NOT_POSTABLE` late, after a repeat that the ledger did not answer, a marked refund whose repeat dies after the ledger, and a sweep while a repeat waits on the ledger | The late answer of the earlier attempt leaves no mark, the repeat that died leaves none either, the sweep refunds it once, and a sweep does not send a refund whose repeat is still waiting | `tests/refunds.rs` of payment-service | yes |
| The ledger and the books of a merchant disagree | Only that merchant is held, with a stored reason, and paid once the books agree | `tests/merchant_reconciliation.rs` and `tests/settlement.rs` of payment-service | yes |
| The reconciliation does not answer or answers a body that cannot be read | The settlement run sends no payout | `tests/settlement.rs` of payment-service | yes |
| Every connection of the pool is in use | 503 `DATABASE_BUSY` with `Retry-After` after the wait, and 503 `DATABASE_UNAVAILABLE` when the database gives no connection | `backend/libs/common/tests/database_pool.rs`, `tests/pool.rs` of membership-service, `tests/history.rs` of payment-service and remittance-service, `tests/flows.rs` of event-flow-service | yes |
| Another transaction holds a row, an advisory lock or a table | 503 `RECORD_BUSY` within the limit, and the connection goes back to the pool | `backend/libs/common/tests/database_locks.rs`, `tests/locks.rs` of five services | yes |
| Kafka delivers a record again, a notice set aside is sent again as a new message whether or not its first copy was counted, or a record cannot be read | The read model counts each record and each notice once, by the `messageId` a notice sent again keeps, and skips the unreadable one | `tests/kafka.rs` of money-query-service and event-flow-service, `backend/libs/common/tests/consumer.rs` | yes |
| A read, a request sent again or a malformed request reaches a service | The status and the body written for each request in `tests/fixtures/answers.json`: 281 of money-service, 39 of remittance-service, 49 of payment-service, 100 of membership-service, 93 of banking-service, and 59 reads of event-flow-service after the first records and after all of them | `tests/answers.rs` of six services | yes |
| A whole stack under traffic with faults of the bank | The money check of `make traffic` finds every leftover explained | `scripts/stack/traffic.py`, see [traffic.md](traffic.md) | partly: `make traffic` runs by hand, no workflow runs it |
| A deadlock between two transactions | It is counted and answered with 503, and the alert `DatabaseDeadlock` fires. In money-service a payment, a capture of a hold, a refund and an adjustment over the same wallet and balance rows wait for each other and all end | `backend/libs/common/tests/database_locks.rs`, `tests/lock_order.rs` of money-service | partly: only money-service checks the order of its locks, for the wallet and the balance rows |
| A migration of the ledger meets a writer that holds the journal, or a concurrent build of an index did not end | Instances that start at once apply the migrations one after the other without a deadlock, the migration gives up after 250 milliseconds for each table, before a request queued behind it is refused, and money-service tries it again until it passes, and the index left behind is dropped and built again, unless its migration is recorded | `tests/posting_xid.rs` of money-service | yes |
| The roles of money-service are made, a database is prepared by the bootstrap and migrated by `money_migrator`, from empty, from one the administrator built or from a bootstrap that stopped half way, by an administrator that is not a superuser, and a password is wrong, swapped or changed | The database and every object end owned by `money_owner`, the migrator refuses a database the bootstrap has not prepared, the bootstrap refuses an object of a role it does not know, an administrator that is not a superuser prepares the database again after the bootstrap gave it away, after a failed bootstrap, on a database 0.21.0 gave away and with the membership 0.21.0 granted it, a bootstrap that never held the lock takes nothing back, a bootstrap keeps a database whose provisioning stopped half way, and an administrator ends every run of the script and of the bootstrap unable to act as `money_owner`, and each role signs in only with its own password | `tests/schema_roles.rs` of money-service, which runs `infra/docker/postgres/create-databases.sh` in its container | yes |
| A migration grants `money_service` a privilege beyond the list or forgets one, or the service tries to rewrite the journal, name what the server gives, rewrite what an approval asked for, become the owner or create an object | The privileges of the service are exactly the list, it owns nothing, has no grant option and can become no role, and each attempt is refused. Every other test runs the application as `money_service` | `backend/services/money-service/tests/privileges.rs` | yes |
| money-service starts as the administrator, as the migrator, with a role granted the owner, a column of the journal, a right to create or an object, or on a schema whose migrations are missing, failed, changed or unknown and older | It refuses to start and names the cause, on a migrated schema as `money_service` it starts, and a migration newer than every one it knows lets it start | `backend/services/money-service/tests/start_checks.rs` | yes |
| Load at the limit of the pool and of the locks | The sizes of the pool and the waits hold | issue [#344](https://github.com/chrysaor/jaypay-rs/issues/344) | planned |
| PostgreSQL fails over or loses its volume | Recovery from a backup | nothing | no |
| A whole availability zone or the cluster is lost | Recovery in another place | nothing | no |

## Models

`make verify STEPS=models` checks the models of the settlement gate with TLC: the rules that [decision 0172](decisions/archive/0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md) chose pass over every state, and the rules it refused still give their counterexample. [`docs/models/settlement-gate/`](models/settlement-gate/README.md) says what each module models, what each case showed and which test of the code has to reproduce it. A counterexample found later is added to a model before the code is changed.

## What the test files share

- The tests of a service are in `backend/services/<service>/tests` and run against PostgreSQL in a container started by Testcontainers. Those of event-flow-service start Kafka the same way.
- `tests/failpoints.rs` names the place where a process dies. With the Cargo feature `failpoints`, which only the tests turn on and no image is built with, the `fail-parallel` crate stops a process at a fail point.
- `tests/orders_of_events.rs` is a property test. It writes no `proptest-regressions` file, because the seed repeats the run.
- Schema tests in money-service, money-query-service and payment-service check the result of retiring the seven views from [decision 0110](decisions/archive/0.17.0/0110-the-services-use-the-crate-under-its-new-name-outlast-and-the-previous-release-reads-its-tables-through-views.md). The rollback version, 0.21.0, uses the Outlast tables. The original migration files and stored saga identities keep their old names.
- CI runs the test binaries of money-service in four shares. `scripts/verify/backend_shares.py` places each binary in the share with the least measured time so far, the longest first, from `scripts/verify/backend-timings.json`, and the first share also runs the unit and the doc tests. A binary without a measured time runs in the share with the least time, and the step says so. A name in the file that is no file of `tests/`, or a name measured twice, fails the step. `VERIFY_BACKEND_PACKAGES=money-service VERIFY_BACKEND_SHARE=2/4 make verify STEPS=backend` runs one share. To refresh the times after a binary was added or grew, save the log of each share of the last run on `develop` with `gh run view --job <id> --log > <file>` and run `python3 scripts/verify/backend_shares.py measure . money-service <file>...`.
- `tests/answers.rs` compares the status and the body of each answer with `tests/fixtures/answers.json`. `WRITE_ANSWERS=<path>` makes it write what it read, for a change of an answer on purpose.

## banking-service

`tests/interrupted.rs` holds the bank until a caller with a timeout of its own has left, lets the bank answer, and finds the answer on the row and the bank asked once after the same request was sent again. It does so for a firm banking request the bank accepts and one it refuses, a charge and a rollback.

`tests/failpoints.rs` stops a process at the fail points of `banking_service::failpoints`: `transfer-before-bank`, `transfer-after-bank` between the answer of the bank and the commit of it, and `transfer-after-settle`. It does so for a firm banking request, a charge and a rollback, and checks that the row is there, that the same request sent again after the lease ends in the right state, and that the bank was asked at most twice, with the same transfer under the same id.

It stops an inquiry at `inquiry-before-bank`, `inquiry-after-bank` between the answer of the bank and the commit of it, and `inquiry-after-note`, and checks that the row stays `PENDING` until it is noted, that the next inquiry after the lease settles it without a send, and that a request sent after an inquiry that stopped on `NEVER_RECEIVED` still lands once.

`tests/inquiries.rs` checks each answer of the bank, an inquiry the bank does not answer, a settled transfer, an unknown id, an inquiry and a send that hold the lease in turn, a request that reaches the bank after an inquiry heard never received and is refused, one that reaches it between the inquiry and the cancel and is stored as paid, a cancel the bank does not answer, and 50 pairs of an inquiry and a send at once, each ending with the money moved once or the request id closed.

## money-service

The statement completeness unit tests check a KRW statement against the previous day's closing balance and independently supplied line counts and gross credit and debit totals. They cover account, currency and revision, the Seoul booking day, duplicate bank transaction numbers, missing lines whose amounts cancel, and arithmetic at the integer limits. Each line must carry the same account, currency, day and revision as the statement. The validator runs only in unit tests. It relies on the caller to authenticate each page and supply independent controls. The aggregate balance comparison remains in use. Live statement intake, matching and cutover approval are separate steps. See the [statement tests](../backend/services/money-service/src/domain/statement/tests.rs).

`tests/failpoints.rs` stops a process at the fail points of `outlast::outbox::failpoints` and `outlast::saga::failpoints`, listed in the documentation of each module, and at those of `money_service::failpoints`: `recharge-before-call` and `recharge-after-call` around the call of a step, `recharge-before-commit` and `recharge-after-commit` around the commit of its answer, and `money-before-commit` and `money-after-commit` around the commit of a request. The tests stop the process at each of them while it sends the charge, sends a rollback the bank refuses, runs the deadline or takes the request, let another process go on, and check that the wallet is credited once, that the charge and the rollback reach banking-service under the one request id at most twice, and that the saga ends or the top-up waits for a review. A payment through `POST /money/decrease` is stopped at the same two points of its commit: it is not answered as paid, nothing is debited before the commit and the debit is whole after it, and its repeat answers as paid with one entry, one debit and one record of the command.

`tests/orders_of_events.rs` is a property test of the `proptest-state-machine` crate against a real PostgreSQL and a bank that keeps its own books.

Each case draws up to 30 events: a top-up, its repeat, a payment through `POST /money/decrease` in up to three copies at once, its repeat, two payments of one member at once, a request whose process dies around its commit, a worker that sends some steps, a worker that dies at a fail point drawn from all of them, a worker that stalls in a call to the bank before or after the bank acted while another worker takes its step over or the deadline passes, so that its answer comes late and after the other, leases that expire, retries and deadlines that come due, a deadline worker that dies, and a bank that confirms, refuses, answers unconfirmed, does not answer, or acts and loses its answer, for the charge and for the refund.

After every event it checks:

- every ledger entry balances
- the ledger and the wallet agree for every member
- money is conserved in the ledger
- no wallet is below zero
- no entry debits a wallet twice
- the bank charged and refunded each request at most once

Then the bank answers again, every request is repeated and the workers run until nothing waits, and it checks:

- every saga ended or reached review
- a top-up credited the wallet exactly when the bank kept the charge
- each wallet holds its opening balance plus the top-ups that succeeded minus the payments answered as debited
- what the bank charged, less what it refunded and the fees, is in the wallets, the payables and the top-ups in review

A failure names the invariant, prints the wallets, the wallet changes, the ledger lines, the sagas and the books of the bank of the shortest order that breaks it, that order, and the command that repeats the run: `PROPTEST_RNG_SEED=<seed> PROPTEST_CASES=<cases> cargo test -p money-service --test orders_of_events`, run in `backend/`.

`make verify` runs 24 cases with a new seed each time, and `PROPTEST_CASES=1000` runs more.

The cash bridge unit tests reject a difference of 150 when the evidenced open movements are 100, 200 and 300. They check the balance equation `L - U_L + U_B = B` using signed ledger-only and bank-only movements with timing evidence supplied by the caller. Each item must use a distinct allocation reference and the same account, currency, business day, cut-off and statement revision as both balances. The bridge checks that the cutoff is the next midnight in the statement domain’s UTC+09:00 calendar. Tests cover matching but invalid cutoffs, a day with no representable successor, and equivalent UTC and UTC+09:00 timestamps at leap-day and year-end boundaries. Items still count after the two-day escalation threshold, and unresolved exceptions stay open even if their amounts cancel. These tests supply the full set of open movements as a fixture. Verifying that set against live bank and ledger records requires a separate check. See the [cash bridge tests](../backend/services/money-service/src/domain/cash_bridge/tests.rs).

The bank statement tests cover a complete replay of an earlier issue and a substituted request ID that leaves the totals unchanged. The fixtures pin the expected issues and the preceding close independently of the changed payload. See the [statement verification tests](../backend/services/money-service/src/domain/statement/tests.rs) and the [expected statement decision](decisions/0201-cash-matching-checks-the-expected-bank-statements.md).

The cash allocation tests cover exact matching, documented batches, concurrent claims and retries. A conflicting allocation leaves its unclaimed members available for a later attempt. The tests use supplied statement evidence and ledger postings. They also check that a new request against an older revision is rejected after a newer allocation commits, even when the requests use different transactions and ledger lines. An exact retry of a committed allocation still returns its saved result. See the [allocation decision](decisions/0200-cash-reconciliation-allocates-each-movement-once.md).

The read-only cash matching report rechecks the bank statement against the supplied inventory of expected issues and prior close. It checks the ledger postings against the supplied count, gross credits and debits, and opening and closing balances for the same account, currency and cutoff. It reports exceptions from both sources and the opening and closing balance gaps. On the same fixtures, the aggregate comparison can agree when different transactions cancel out or explain a gap of 150 across payouts of 100, 200 and 300. The report still identifies the affected requests. Live use requires independent evidence that the bank inventory is current and authentic and the ledger controls are complete. See the [cash matching tests](../backend/services/money-service/src/domain/cash_match/tests.rs).

The [payment debit comparison tests](../backend/services/payment-service/src/domain/debit_check/tests.rs) use payment state and ledger entries with `CHANGE`/`PAYMENT` command evidence at the same exclusive cutoff. Each source supplies independent controls bound to its source, cutoff, generation and watermark. The controls include the debit keys, a versioned SHA-256 digest of each debit and checked 128-bit gross and net totals. The ledger digest sorts the lines before hashing. Payment gross and net sum the original price and payout of paid and settled payments. Ledger gross and net sum the KRW `WALLET` amounts and the negated KRW `MERCHANT_PAYABLES` amounts.

The comparison checks page coverage, item counts and both sets of controls before reporting differences. Unknown boundaries, duplicate identities or disagreement with the controls make the evidence incomplete. The regression drops the same debit from both sets of pages and adjusts their item counts. The original controls still catch the omission. When both sets of evidence pass their own controls, the comparison reports missing, unexpected and mismatched debits by request ID. Paid and settled payments require their original debit, failed payments require its absence and requested payments stay pending. The property test checks independently computed fees after each generated payment and requires one missing and one unexpected debit when a ledger key changes without changing any amounts.

The [payment persistence tests](../backend/services/payment-service/tests/persistence.rs) exercise a bounded export from PostgreSQL. A read-only `REPEATABLE READ` transaction reads the full visible inventory to build controls, then checks a separate pass through pages ordered by payment ID against those controls. The test approves a payment and inserts another from a separate connection between the reads. The original snapshot retains the requested payment and its original inventory. A fresh snapshot sees the approval and the new payment.

The first statement supplies the exclusive cutoff and a local transaction watermark from `pg_snapshot_xmin`. Each capture requires a unique nonzero generation from its caller. The watermark identifies a local snapshot boundary. Resuming an export or reconstructing history requires additional evidence. A live exporter must select the debit entries, link each entry to its command and establish cutoff membership and freshness for both sources. Controls computed from the same incomplete pages cannot establish source completeness.


`tests/bank_balance.rs` holds a second property test, for the sums the comparison of the bank balance keeps. It draws up to 39 entries of eleven kinds of key and of accounts, each with a time and a delay of less than 2 days before it is committed, and the days that are compared. After each comparison it verifies the kept sums and checks that the verification is `VERIFIED` and that the kept sums, the sums of the whole ledger and the counts of the entries and the lines are what the test itself adds up from the entries it drew. The other tests of the verification and the tests of the quarantine order their steps with a lock on a table or the advisory lock of the comparison that a statement waits for, and none sleeps for a time it guesses. A failure prints the day, the row and what was expected, and the command that repeats the run: `PROPTEST_RNG_SEED=<seed> PROPTEST_CASES=<cases> cargo test -p money-service --test bank_balance any_entries`, run in `backend/`.

## remittance-service

`tests/answers.rs` sends two remittances, a repeated request, the history of each member and 32 malformed requests, and compares the status and the body of each answer with `tests/fixtures/answers.json`.

`tests/failpoints.rs` stops a process at the fail points of `remittance_service::failpoints`:

| Fail points | Where |
| --- | --- |
| `sender-check-before-call`, `sender-check-after-call` | around the check of the sender at membership-service |
| `receiver-check-before-call`, `receiver-check-after-call` | around the check of the receiving member at membership-service |
| `account-check-before-call`, `account-check-after-call` | around the check of the bank account at banking-service |
| `claim-before-commit`, `claim-after-commit` | around the `INSERT` that stores the remittance as `REQUESTED` |
| `debit-before-call`, `debit-after-call`, `debit-before-commit`, `debit-after-commit` | around `POST /money/decrease` and around the status change that follows its answer |
| `credit-before-call`, `credit-after-call`, `credit-before-commit`, `credit-after-commit` | around `POST /money/increase` and around the status change that follows its answer |
| `start-transfer-before-commit`, `start-transfer-after-commit` | around the change from `DEBITED` to `TRANSFERRING` |
| `transfer-before-call`, `transfer-after-call` | around `POST /banking/firmbanking/request` |
| `confirmation-before-call`, `confirmation-after-call` | around `POST /ledger/transfers/confirm` |
| `transfer-before-commit`, `transfer-after-commit` | around the status change that follows the answers of the bank and the ledger |
| `refund-before-call`, `refund-after-call`, `refund-before-commit`, `refund-after-commit` | around `POST /money/refund` and around the status change that follows its answer |
| `sweep-before-commit`, `sweep-after-commit` | around the `UPDATE` with which the sweep picks and counts one remittance |
| `void-before-call`, `void-after-call` | around `POST /money/increase/void` or `POST /banking/firmbanking/void` of a refund by hand |
| `close-by-hand-before-call`, `close-by-hand-after-call` | around `POST /banking/firmbanking/close-as-not-paid` of a closing as not paid |
| `inquiry-before-call`, `inquiry-after-call` | around `POST /banking/firmbanking/inquire` of a repeat, the sweep, a retry or a refund by hand |
| `review-before-commit`, `review-after-commit` | around the transaction of an action on a remittance in review |

The tests stop the process at each point of a remittance to a member, of one to a bank account, of one whose credit money-service refuses and of one whose transfer the bank refuses, carry the remittance on once through a repeat of the request and once through the sweep, and check:

- it ends as it would have
- every move reached money-service and banking-service under its one request id
- the balances are those of one debit and one credit or refund
- the transfer landed and was confirmed in the ledger once

A process that dies before the remittance is stored leaves nothing for the sweep, and the test checks that no money moved.

Two more tests stop the sweep around its count and a refund by hand around its void and its commit, one stops the sweep around an inquiry and between its answer and the commit, for a transfer the bank applied and one it refused, and checks that the transfer lands at most once and the sender is refunded at most once, and one retries a remittance whose refund by hand died after the void: the credit is refused and the sender is refunded once.

Another stops a sweep of two remittances after it counted the first and in the first call for it, and checks that the second lost no sweep, and one lets the store fail for the first status change of a sweep and checks that the sweep still finishes the other remittance.

Another holds two copies of a first request at `claim-before-commit` until both found no remittance, so both run the `INSERT ... ON CONFLICT (request_id) DO NOTHING`, and checks that only the copy whose insert stored the row writes `REMITTANCE_REQUESTED`, so the flow holds it once. The other copy carries the remittance on meanwhile, so `SENDER_DEBITED` can reach the flow before `REMITTANCE_REQUESTED`, and the test does not fix their order.

One stops a closing as not paid around its call to `POST /banking/firmbanking/close-as-not-paid` and checks that the sender is refunded once when the closing is sent again.

`tests/orders_of_events.rs` is a property test of the `proptest-state-machine` crate against a real PostgreSQL and stand-ins for membership-service, money-service and banking-service that record every move they applied by its request id.

Each case draws up to 30 events: a remittance to a member or to a bank account in up to three copies at once, its repeat, a request whose process dies at a fail point drawn from all of them, a request, a sweep or a retry in review that stalls in a call to money-service or banking-service before or after the other side acted while the same request is repeated, the sweep runs or the remittance is retried in review, so that two runs reach the same step and the answer of the first comes late, where the call answers each of the two runs in its own way, applied, refused, not answered or applied with the answer lost, and the process of the first may then die at a fail point, a debit, a credit, a refund, a confirmation in the ledger and a bank transfer that are applied, refused, not answered, or applied with the answer lost, member and account checks that do not answer, a bank that answers or does not answer a cancel, a closing as not paid by a person and a bank that then pays a transfer a person closed, inquiries about a transfer that the bank answers truthfully, as still processing, as being sent, as not reached, as refused although the money moved for a transfer that landed, or that are not answered, a sweep that comes due, a sweep that runs or dies at a fail point, five sweeps in a row that use up the attempts, and a retry of a remittance in review.

The stand-ins keep the first answer of a request id as money-service and banking-service do: a move that was applied or refused answers every repeat the same way, a call that was not answered decides when it is repeated, and a refused refund may go through later. So two runs never hold a success and a refusal of one move.

After every event that runs the service it checks:

- the sender of a remittance is debited at most once and its receiver credited at most once, each by its amount
- a remittance is refunded at most once and only after its debit
- it never both reaches its receiver and is refunded unless a person closed its transfer as not paid without an answer of the bank
- each remittance whose money went out twice is marked `paid_after_refund` once settled
- a bank transfer lands at most once per request id
- a request id always names the same move
- what left the senders, plus what went out twice, is with the receivers, at the bank, refunded or in transit
- a final status matches the money that moved, `COMPLETED` one debit and one credit or one transfer that landed and was confirmed in the ledger, `REFUNDED` one debit and one refund, or also a landed transfer when a person closed it without the bank, `FAILED` nothing
- an unfinished remittance without sweeps left is listed for review
- an answer with a remittance never changes
- no status goes back and an ended remittance stays as it ended
- the flow of a remittance holds its request, `REMITTANCE_REQUESTED`, and each of its money moves, `SENDER_DEBITED`, `RECEIVER_CREDITED`, `BANK_TRANSFERRED` and `SENDER_REFUNDED`, at most once

Then every service answers again, every request is repeated once and the sweep runs until no remittance waits for one, at most five times, and it checks that every remittance ended or is listed for review.

A failure names the invariant, prints the remittances and the moves the other services applied for the shortest order that breaks it, that order, and the command that repeats the run: `PROPTEST_RNG_SEED=<seed> PROPTEST_CASES=<cases> cargo test -p remittance-service --test orders_of_events any_order`, run in `backend/`.

`make verify` runs 128 cases with a new seed each time, in about 8 seconds on an idle machine, and `PROPTEST_CASES=5000` runs more. The test reads the rows over a connection of its own and asks for the reviews only when a remittance has no sweep left, because the time of a case is the number of round trips to PostgreSQL.

A second test in the file runs the order in which a refund by hand used to pay twice, a credit or a transfer that was applied with its answer lost, five sweeps and the refund, and checks that the refund is refused, that nothing is refunded and that the remittance completes once the call answers.

A third test holds a request after money-service credited the receiver, or after the bank took the transfer, completes the remittance with a repeat, and then lets the stand-in answer the held request as refused, which money-service and banking-service never do for a request id they applied. It checks that the remittance stays `COMPLETED` and nothing is refunded, so that the status a step moves on from guards the row against any late answer.

An order also holds a refund by hand of a remittance, whose process may die at a fail point around the void, around the commit or at a step, and voids that are answered, not answered or applied with the answer lost.

The stand-ins void as money-service and banking-service do: a void of an id that was applied answers `APPLIED`, a void of an id nothing was stored under makes every later request with it fail, and a transfer that got no answer cannot be voided until a request for it was answered. An inquiry answers `APPLIED`, `REFUSED`, `VOIDED`, `NO_TRANSFER` for an id the bank never got, and `NEVER_RECEIVED` for a transfer that was asked without an answer, which closes the id as the bank does. A remittance whose bank still processes its transfer is swept without a limit, so it counts as having sweeps left.

The orders hold no network fault between the services and no other service that restarts.

A fourth test closes two transfers to a bank account that got no answer as not paid, one whose cancel the bank does not answer and one whose cancel it answers, lets the bank pay the first or not, and checks that only the first is marked `paid_after_refund` and listed, and only when the bank paid it.

## payment-service

`tests/merchant_reconciliation.rs` breaks each equation, by changing the answer of the stand-in ledger or a row of the `payment` or `payout` table, and checks that the mismatch is stored, that the gauges show it, that only that merchant is held with its reason, that the mismatch is resolved and the payout sent once the books agree again, and that payments in flight raise no mismatch. `tests/merchant_reconciliation_schedule.rs` changes the schedule and moves `checked_at` back, without waiting, and checks that a shorter schedule reconciles at the next check, a longer one does not, a second instance with another variable follows the stored schedule, and an operator reconciles again whatever the schedule. `tests/orders_of_events.rs` checks at the end of every case that every merchant reconciles.

`tests/settlement.rs` answers the reconciliation with each of the three counts off and checks that the run sends no payout and stores the stop with its reason, and with 500, an empty body, `{}`, a missing count, a body that is not JSON and no answer within the timeout, and checks that the run sends no payout and stores no stop. It runs four runs at once on a ledger that is off and checks one stop, keeps the stop through a run on a ledger that reconciles again, refuses lifts without a reason or a name, and checks that the run after a lift pays and that a later stop keeps the lift. `make smoke` checks that a stack whose ledger reconciles has no stop in force, that an operator may not lift one and that an admin is answered `PAYOUTS_NOT_STOPPED`, which shows that the gateway names the admin.

`tests/settlement.rs` also brings about each way a run could leave a payment of a merchant with a bank account `PAID`, [#547](https://github.com/chrysaor/jaypay-rs/issues/547): banking-service answers 500, 502, 503, 401, 403 or 429 about the account, and the payment is neither held as `NO_BANK_ACCOUNT` nor paid until it answers; 30 payments of a merchant without an account, a merchant whose lookup is not JSON and one answered 503 come before a merchant with an account, and the run pays the last and asks for each account once; another run holds the lock of a merchant's payouts, and the run leaves that payment to the next run and pays the one after it; a payout whose attempt the bank keeps processing does not hold back the payments after it; and `settle_once` counts each outcome of a run in `jaypay_settlement_runs_total` and logs a run the store stopped.

`tests/answers.rs` takes two payments, sends one again, reads the history, the merchants and the payout stop, sends 38 malformed requests, and compares the status and the body of each of 49 answers with `tests/fixtures/answers.json`.

`tests/failpoints.rs` stops a process at the fail points of `payment_service::failpoints`, one before and one after each change of state and each call to another service:

| Where | Fail points |
| --- | --- |
| A payment request | `payment-before-claim` and `payment-after-claim` around the commit that stores the payment as `REQUESTED`, `payment-before-debit` and `payment-after-debit` around `POST /money/decrease`, `payment-before-conclude` and `payment-after-conclude` around the commit of `PAID` or `FAILED` |
| The sweep | `sweep-before-pick` and `sweep-after-pick` around the `UPDATE` with which the sweep picks and counts one payment, then the fail points of the debit and of the conclusion of that payment |
| The retry of a review | `review-before-note` and `review-after-note` around the commit of the row of `review_action`, then the fail points of the debit and of the conclusion |
| An ask about a payout | `ask-before-note` and `ask-after-note` around the commit of the row of `review_action`, then the fail points of a settlement run from the transfer on |
| A close as not paid | `settlement-before-inquiry` and `settlement-after-inquiry` around the inquiry before the close, `settlement-before-void` and `settlement-after-void` around `POST /banking/firmbanking/void`, `settlement-before-close-by-hand` and `settlement-after-close-by-hand` around `POST /banking/firmbanking/close-as-not-paid`, `action-before-note` and `action-after-note` around the commit of the close and its row of `review_action` |
| A settlement run | `settlement-before-reconciliation` and `settlement-after-reconciliation` around `GET /ledger/reconciliation`, `settlement-before-stop` and `settlement-after-stop` around the commit of a payout stop, `settlement-before-account` and `settlement-after-account` around `GET /banking/account/{membershipId}`, `settlement-before-record` and `settlement-after-record` around `POST /ledger/payouts`, `settlement-before-attempt` and `settlement-after-attempt` around the commit of a payout attempt, `settlement-before-transfer` and `settlement-after-transfer` around `POST /banking/firmbanking/request`, `settlement-before-answer` and `settlement-after-answer` around the commit of the answer of the bank, `settlement-before-confirm` and `settlement-after-confirm` around `POST /ledger/payouts/confirm`, `settlement-before-settle` and `settlement-after-settle` around the commit of `SETTLED` |
| A refund | `refund-before-ask` and `refund-after-ask` around the transaction that stores the refund and the totals of its payment, `refund-before-ledger` and `refund-after-ledger` around `POST /ledger/refunds`, `refund-before-conclude` and `refund-after-conclude` around the commit of its outcome, and in the sweep `refund-sweep-before-pick` and `refund-sweep-after-pick` around the `UPDATE` that picks one `REQUESTED` refund. `refund-before-staff` and `refund-after-staff` sit around the commit of the action of an operator |

The tests stop the process at each of them and check that a repeat of the request, the sweep or the retry of an operator ends the payment with one debit or none, that the next settlement run pays the merchant out once, that a run that died while the bank lost its answer does not go on to a second account, that a refused payout is replaced once on the new account, that a run that died around the payout stop sent nothing and left one stop, and that a close as not paid that died at any of its points and is sent again closes the payout once, and the payment is settled by that payout without a new attempt once the bank pays it late. Another test stops a sweep of two payments after it counted the first and before the debit call for it, and checks that the second lost no sweep, and one lets the store fail for the first status change of a sweep and checks that the sweep still finishes the other payment. Another holds two copies of a first request at `payment-before-claim` until both found no payment, so both run the `INSERT ... ON CONFLICT (request_id) DO NOTHING`, and checks that only the copy whose insert stored the row writes `PAYMENT_REQUESTED`, so the flow holds it once. The other copy carries the payment on meanwhile, so `PAYER_DEBITED` can reach the flow before `PAYMENT_REQUESTED`, and the test does not fix their order.

`tests/orders_of_events.rs` is a property test of the `proptest-state-machine` crate against a real PostgreSQL and stand-ins for money-service and the bank that keep their own books by request id.

Each case draws up to 30 events: a payment in up to three copies at once, its repeat, two payments of one member at once, a request, a sweep, a retry of an operator or a settlement run that dies at a fail point, a top-up of the wallet, sweeps and settlement runs, alone or several at once, a run that stalls in the call to the bank before or after the bank acted while another run settles, while the merchants change their accounts or while they are switched off, a merchant that changes its account, a merchant that is switched off or on with another fee rate, an admin who lifts the payout stop, a money-service that debits, refuses for the balance, does not answer, or debits and loses its answer, a ledger that records or confirms a payout, does not answer, or acts and loses its answer, a reconciliation that is balanced, off or unread, a refund by staff of an amount or of all that is left, in one or two copies under one `Idempotency-Key` or dying at a fail point of a refund, a ledger that records a refund, does not answer, or records it and loses its answer, a refund sweep that runs or dies at a fail point, a bank that confirms, refuses, does not answer, or pays and loses its answer, payouts nobody could ask about for longer than `PAYOUT_UNANSWERED_REVIEW_SECONDS`, and an operator who closes a payout as not paid, which the bank may pay later.

After every event it checks:

- each payment debited its payer at most once and by its price
- at most one payout landed at the bank for it over all its attempts, by the stored payout and on the stored account, unless one of the two that landed is an attempt a person closed as not paid without the bank, which a run names `CLOSED_BUT_PAID` and the reconciliation holds its merchant for until an operator acknowledges it
- its fee and payout add up to its price
- an attempt was replaced only after the bank refused it
- nothing went to the bank while a payout stop was in force or the ledger was off or unread, nor for a merchant that was switched off before the run read its list
- the status agrees with the money
- the refunds of a payment stay within its price and its fee, match its totals, reach the payer once and only through the ledger
- a refund the ledger recorded is never refused
- the debits less the refunds equal the payouts that landed, the fees kept and the payouts still owed
- the flow of a payment holds its accepted request, `PAYMENT_REQUESTED` as `SUCCEEDED`, the debit of its payer, `PAYER_DEBITED`, and the steps `SETTLEMENT_STARTED` and `MERCHANT_PAID_OUT` as `SUCCEEDED` at most once, also when several runs settle it at once, and `MERCHANT_PAID_OUT` as `FAILED` at most once for each attempt the bank refused

A request that is refused before a payment is stored writes `PAYMENT_REQUESTED` as `FAILED` each time it is asked.

Then every call answers again, every request is repeated and the sweep and the settlement run, and it checks that each payment ended as `FAILED` or `SETTLED`, or as `PAID` refunded down to the fee it keeps, or waits in the review list, behind the payout stop, behind a switched-off merchant or behind a payout the bank refused on the account the merchant still has.

Then the stop is lifted, the merchants are switched on and register another account, and every payment and every refund must end.

A failure prints the invariant, the shortest order of events that breaks it, the payments, attempts and books it left, and the command that repeats the run with `PROPTEST_RNG_SEED`.

It runs 128 cases, and `PROPTEST_CASES` sets another number.

It draws no fee rate of 100 percent, because a payment whose payout is 0 never settles: money-service records no payout of 0.

- `tests/settlement_reports.rs` runs the migrations of payment-service and money-service on one PostgreSQL, starts the ClickHouse image of `compose.yaml` with the two configuration files of the stack, and compares each report with a query on PostgreSQL for the same question. The report by domain is checked against one entry of each kind of key and of account, with the domain each must get. It fails when a view of the configuration is read by no report, so a migration that renames a copied column fails it. It also checks what `settlement_site` is refused, that no account of Grafana or of the Collector signs in, what `clickhouse_payment` is refused, and, with a copy every 2 seconds, that a copy that fails shows its failure and its growing age and follows again afterwards.

## event-flow-service

The tests in `backend/services/event-flow-service/tests` run against PostgreSQL and Kafka in containers started by Testcontainers. `answers.rs` writes three batches of records to three partitions, malformed ones among them, and starts two instances with a database each. The first reads from the start and is stopped and started again between two batches, the second starts after everything is written. It compares 59 reads of the first after the first batch and after all of them with `tests/fixtures/answers.json`, and the answers of the second with those of the first.

## wallet-service

The tests in `backend/services/wallet-service/tests` run against PostgreSQL in a container started by Testcontainers. `frame.rs` checks that the service reports its database on `/health/ready` and stops when PostgreSQL does, that its management port reports the pool and that it answers 404 on a route it does not have. It applies the migrations of the outbox, inbox, deadline and saga modules of the outlast version that `backend/Cargo.toml` names to a second database and checks that the migrations of wallet-service create the same columns with their identity, indexes, constraints and triggers, so an upgrade of outlast that changes one of them in these tables fails it until wallet-service adds the migration too. It compares the modules by name, because the build of the whole workspace turns on the other modules of outlast that money-service uses. `top_up_saga.rs` runs the top-up saga through its outbox and deadline workers against membership-service, banking-service and the ledger routes of money-service played by local HTTP servers: a charged top-up is credited under its `requestId` by `wallet-service`, a member or an account not confirmed and a refused charge are voided, a charge refused although the money moved is held for review, an unsettled charge is voided before the bank is asked to roll it back, a refund the bank does not confirm is held in suspense and released when it does, a refused refund is held for review, a step whose answer was lost is sent again under the same `requestId`, a step the ledger refuses or cannot post ends the top-up with the refusal, a step `TOP_UPS_NOT_OPEN` answered waits and is sent again, and a top-up started twice runs once. Through `POST /wallet/top-ups` it checks that the route starts a top-up the workers credit and publishes each flow step, that a repeat answers the first top-up as it stands and starts nothing, that the same `requestId` for another order answers 409 `REQUEST_ID_REUSED`, that a closed route and a malformed order start nothing, that a failed top-up and one given up at its deadline publish `RECHARGE_FAILED` once with their reason, that two instances that take the same top-up at once, and the running workers of two instances, charge and credit it once, and that the answer of a charge that comes after its lease ended and another instance took the step over and moved the top-up on changes nothing, so `BANK_CHARGED` is told once and the credit is sent once.
