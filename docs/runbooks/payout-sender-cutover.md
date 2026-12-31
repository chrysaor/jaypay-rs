# Rehearse a stopped payout sender cutover

Use an isolated environment and synthetic payments. The rehearsal starts after the separate [handover of payout authority](payout-authority-cutover.md) has reached `MONEY`. Exercise the order in [decision 0172](../decisions/archive/0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md) with authority held by money-service throughout. Keep a global staff stop in force, close both the ledger posting gate (P1) and dispatch permission gate (P2), and set approved grants to zero. Run the [settlement gate models](../models/settlement-gate/README.md) with `make verify STEPS=models` to check the modeled sequence.

For a local walkthrough, read `build/models/settlement-gate/cutover_rollback_after_verification/log.txt`. The witness intentionally violates `NoRollback`. Follow `Drain` through `Probe` and `Verified` to `ProbeRollback` and `RolledBack`. Check that the first set of denials is cleared before the second set is collected. The model assumes successful revocation and represents evidence as transitions. The following steps require separate observations from a real rehearsal.

Before the rehearsal and after a rollback, check the banking database for shared request IDs with `SELECT count(*) FROM payout_batch_attempt p JOIN bank_transfer t ON t.request_id = p.attempt_key`, and the same for `payout_attempt`, which 0.22.0 has and nothing writes any more. Require zero. For any overlap keep sending stopped, retain both records and reconcile each against independent bank evidence. Ordinary inquiry can cancel a request on an older instance. Do not use it to investigate an overlap or retry under a replacement ID.

All banking writers must run the request lock before relying on this check. Earlier binaries and direct SQL can bypass it. Keep the stop through mixed versions and rollback. A different request ID can still reach the legacy sender. Complete the separate credential and sender checks below.

Use read-only requests for this assessment. On 0.22.0 the handover command is gone. If authority has not reached `MONEY`, stop the rehearsal and follow the [upgrade instructions](payout-authority-cutover.md).

- Read `GET /settlement/payout-authority`. In `MONEY`, `newEffectsAdmitted` is true even under a global stop. A true `drained` value means there are no open permits. Account for every unresolved attempt in the drain step.
- Read `GET /settlement/payout-stop`. Require `newPayoutsStart` to be false and confirm the global staff block in money-service. An unreadable control can also prevent payouts. Verify denial at each gate.
- Exclude `POST /banking/firmbanking/inquire` from the rehearsal because it can change state.

| Step | Evidence to collect |
| --- | --- |
| Expand | Record the previous and candidate image digests and platforms, environment, control incarnation, role and credential identities and rehearsal run ID. Establish positive controls in isolation while the stop holds. Show that the old binary can reach the protected paths using its old permissions in separate probes against disposable data and a stand-in bank. |
| Observe | Inventory every old replica, job, pooled connection and sender. Record open permits, committed grants whose answers may still arrive, unproven bank outcomes and in-flight requests. |
| Stop | Verify the global staff stop, both gate denials and zero approved grants before advancing. Retain the stop through rollback. |
| Drain | Account for late grants and every open permit and unproven attempt using durable evidence. A timeout or lease expiry leaves the outcome unresolved. Hold if any record or active session is unaccounted for. |
| Move rights | Remove the old writer's protected table access and end surviving sessions. Remove its ability to reach or authenticate to the bank. PostgreSQL checks `CONNECT` at startup, and treatment of established connections after a Kubernetes NetworkPolicy change depends on the network plugin. [PostgreSQL privileges](https://www.postgresql.org/docs/18/ddl-priv.html) and [Kubernetes NetworkPolicy](https://kubernetes.io/docs/concepts/services-networking/network-policies/#networkpolicy-s-impact-on-existing-connections). |
| Verify | Run the actual old binary with the recorded digest and platform. Test both fresh and already-established writer and sender paths. Require an explicit denial or observed termination for each path, plus unchanged protected rows and zero bank calls or late movements. A timeout or the absence of traffic is insufficient. |
| Roll back stopped | Reassert both gate closures before changing the application version. Roll back only to a release that understands `MONEY` and the current schema. Confine pre-handover binaries to isolated denial probes. If no compatible release exists, remain stopped and fix forward. Keep `MONEY`, the global stop and zero grants. Preserve the new records and leave old roles, credentials and sender access revoked. Repeat the denial and no-effect probes after rollback. |

Set `BANKING_PREPARE_PAYOUTS` and `MONEY_PAYOUT_DISPATCH_GRANTS` to `false` during the stopped rehearsal of the gates above: [the value files set them](#where-the-switches-are-on), so leaving them out of an overlay no longer turns them off. Migration 0021 adds empty tables for approved and admitted remittances. Set `REMITTANCE_TRANSFER_PROOFS` to `false` too. The cutover itself switches them on under the stop, in [the order of the switches](#the-order-of-the-switches).

The proof read shares request capacity with the waiting remittance. A single instance with `WORK_AT_ONCE=1` cannot serve both at once. Before enabling this path, test with concurrent senders and keep capacity available for proof reads. At saturation expect 503 `SERVICE_BUSY` on the read, no new approval and a remittance in `TRANSFERRING`. After capacity returns, verify inquiry and recovery with the same key and a single debit and transfer.

Before any future isolated test, stop old writers and reconcile open transfers. Check the direct identities in both directions. Verify that every remittance instance can serve the proof before testing restricted banking with `SERVICE_REMITTANCE_URL`. Banking writes the approval on the first matching request. Never seed it by hand. An older instance without the proof route leaves a new request unresolved. Inquire with the original key. For rollback, stop sending, preserve approvals and admissions and reconcile pending requests before withdrawing the reader. Never mix it with unrestricted writers, even during rollback.

Payment-service of 0.23.0 has no sender of one payout for each payment and no switch for the batches: the job `pay-merchants-by-batch` asks for them in every instance, decision [0323](../decisions/0323-the-sender-of-one-payout-for-each-payment-is-deleted.md). The closure of the old payouts, their preview and forecast and the handover of a payout were requests of earlier candidates of 0.23.0 and are in no release, so a database comes to 0.23.0 only after [its old payouts ended](old-payouts-before-0-23-0.md). What stays here is what an operator still does: the switches of banking-service and money-service, the seed of the payout accounts, the rows the two closures left, a restore, and the reads of a merchant that waits.

`BANKING_PREPARE_PAYOUTS` and `BANKING_SIMULATE_PAYOUTS` are on in [the value files of this repository](#where-the-switches-are-on). banking-service sends [batches](../flow-states.md#a-batch-of-payouts-at-the-bank) since its migration 0027 and prepares them only with `BANKING_PREPARE_PAYOUTS`. The values send no money by themselves: a batch leaves only for a merchant whose payout account is designated and eligible, within limits above zero that the owner approved, and while no stop is in force. Apply payment migration 0069 and banking migration 0027 before starting the new binaries. Verify direct identities and follow [the order of the switches](#the-order-of-the-switches). Check one batch, one booking, one entry of the bank for the batch and one confirmation for each payment. A verified full return adds one entry for the batch and one reversal for each payment. Every run of `pay-merchants-by-batch` asks again for each open batch, so a batch that waited behind a stop or a full round is sent by the first run after the stop is lifted or a round has room, without a person. To turn the batches off, stop every payout, see [the stop](payout-stop.md). 0.22.0 does not read `payout_batch`, so none of its instances is [started again](release-flow.md#the-oldest-release-to-go-back-to).

### The requests of the cutover through the admin console

The staff send the requests of the cutover through the admin listener of the gateway, signed in to the admin console. The gateway takes the staff member from the token and removes every staff header a caller sends itself, so the rows name the person who signed in. The customer site has none of these routes. All of them go away with the old sender once the cutover is over.

| Request | Path at the admin listener | Roles of the token |
| --- | --- | --- |
| [The preview of the payout accounts](#the-seed-of-the-payout-accounts) | `GET /api/payment/payment/payout-accounts/preview` | `admin` |
| The seed | `POST /api/payment/payment/payout-accounts/seed` | `admin` and `settlement-admin` |

- `admin` is the role of the admin console that opens the route, and `settlement-admin` is the role payment-service asks for. A write needs both in the same token: the gateway passes the roles of the token on these two routes, and payment-service answers 403 without `settlement-admin`. No user of the local realm holds both, so give one staff member both roles for the seed and take `admin` or `settlement-admin` away after it.
- The console has no page for them. Send each with the access token of the staff member as `Authorization: Bearer`, the one the console itself sends. The gateway checks the token and answers 401 or 403 before any service is asked.
- The stop and its lift stay on [the settlement site](payout-stop.md), and the limits in [the database](payout-budget-limits.md).

### The order of the switches

Every switch below is off when no value names it and is read once, when an instance starts. [The value files of this repository set all of them](#where-the-switches-are-on). In an environment that holds payments, change them only while the stop of every payout is in force, one after the other, and roll the service out each time. After each, check every instance, not the service: an instance that still runs with the old value does the old thing.

The switches work only where the services prove their names, `SERVICE_IDENTITY` `proven`. The routes of the batches, of the payout accounts and of the proofs take a caller by its token alone, and a caller whose name is only declared gets 403. `deploy/envs` and `infra/docker/compose.yaml` [prove them](compose-identity.md). `make verify STEPS=charts` fails on a file that sets a switch for a service whose name is only declared, and on a set of switches that leaves out one that another needs, `scripts/verify/payout_switches.py`.

### Where the switches are on

`infra/docker/compose.yaml` and the values of `deploy/envs/local`, `dev` and `prod` set all seven switches of the table below to `true`, [decision 0324](../decisions/0324-the-value-files-switch-the-payouts-by-batch-on.md). The rehearsal of `make compose-rehearsal` writes every one of them as `false` into its overlay and switches them on in the order of the table.

**A new database pays nobody at first.** payment-service designates the first payout account of a merchant when it is admitted, and banking-service pays to an account only two banking days after its designation. So on a stack that `make up` or a first rollout starts from nothing:

- A paid payment stays `PAID`. No payout of one payment exists, and no batch is made before the account is eligible and a limit is approved.
- The merchant page shows the payout account as waiting until the job `designate-first-payout-accounts` designated it, and as designated and not paid to yet after that.
- From 09:00 of the payout day the Payout batches page lists the merchant with why it waits, and an hour later `PaidPaymentNotPaidOut` fires and stays. It is true: the merchants are not paid.
- `make smoke` and `make seed` approve no limit. [The limits](payout-budget-limits.md) start at 0, and a limit above zero is approved by two people each time.

**An environment that holds payments** comes to 0.23.0 only after [its old payouts ended](old-payouts-before-0-23-0.md): payment-service of 0.23.0 does not start on a database where one is open. It takes the values under the stop of every payout, in [the order of the switches](#the-order-of-the-switches), and with [the seed](#the-seed-of-the-payout-accounts) of this page.

Before the old sender was deleted, rolling the values out was tried on a Compose stack with one instance of each service, where the old sender had paid 125 payments and three of its payouts were waiting for the bank. That candidate still had `PAYMENT_PREPARE_PAYOUTS`, and 0.23.0 refuses to start on such a database, so the trial is kept as what it showed then:

| | Under the stop of every payout | Without a stop |
| --- | --- | --- |
| Payments that were paid and not tried yet | Stay `PAID`, nothing is sent | The same |
| Payouts the old sender had open at the bank | Stay as they were, nothing asks the bank for a new transfer | The same |
| Payments made afterwards | Stay `PAID`, in no batch | The same |
| Transfers of the bank whose money moved twice for one payment | 0 | 0 |

Neither sent money twice. With the nine values of that candidate set to `false` again, its old sender paid the 35 payments that had waited within two minutes after the stop was lifted, each once. No release has that way back, see [the stops](#stop-the-batches-once-they-are-on).

**`BANKING_SIMULATE_PAYOUTS` in `prod`.** banking-service has one bank, the simulated one, which also answers the top-ups and the transfers of the members. The switch says that a granted batch is sent to that simulation. With preparation on and this switch off, banking-service keeps a batch and takes its grant and sends it nowhere, because no other sender of a batch exists. So `prod` has it on like every other file, and no real money moves in any environment of this repository. When a real bank is connected, read this value first: while it is on, the batches go to the simulation and no money reaches a merchant, whatever the other transfers use.

| # | Switch | Service | What it adds | Check on every instance |
| --- | --- | --- | --- | --- |
| 1 | `MONEY_PAYOUT_DISPATCH_GRANTS` | money-service | The routes of the batches and the grants | `GET /ledger/payout-batches/recorded/{paymentId}` answers and is no 404 |
| 2 | `BANKING_PAYOUT_ACCOUNTS` | banking-service | The routes of the payout accounts | A read of a payout account is no 404 without a body |

Payment-service designates the first payout account of an admitted merchant without a switch. [Seed the payout accounts](#the-seed-of-the-payout-accounts) of the merchants that came from a release before 0.23.0 once 2 is on. After the two banking days a payout account waits:

| # | Switch | Service | What it adds | Check on every instance |
| --- | --- | --- | --- | --- |
| 3 | `REMITTANCE_TRANSFER_PROOFS` | remittance-service | The proof of a transfer of a member, which banking-service asks for once 4 is on | One remittance of a member goes through after 4 |
| 4 | `BANKING_PREPARE_PAYOUTS` with `BANKING_SIMULATE_PAYOUTS` | banking-service | The preparation of a batch, and the simulated bank for it | The instance started: it refuses to start with 4 and without 2, with simulation and without preparation, and without `SERVICE_REMITTANCE_URL` |
| 5 | `BANKING_DELIVER_PAYOUT_EVIDENCE` | banking-service | The delivery of what the bank did with a batch to the ledger | `payout_batch_delivery` has no row that stays due |
| 6 | `PAYOUT_DECIDING_ROUNDS` | money-service | The scheduled reconciliation of the ledger, each minute, decides a round: a clean one starts the next round and sets what the round used back to zero | Under the stop only that the instance started with the value: it refuses to start with anything but `true` or `false`. After the lift, `payout_round_id` in [the query below](#the-order-of-the-switches) |

- 3 comes before 4 because an instance of banking-service with preparation on asks remittance-service for the proof of every transfer of a member, and one that gets none leaves the remittance in `TRANSFERRING`.
- Payment-service runs the job of the batches in every instance whatever the switches say. While the routes of 1 or 2 answer 404, a run ends before it makes a batch and sends nothing, which `tests/old_sender_is_gone.rs` of payment-service keeps, and the payments stay `PAID`. So the stop of every payout stays until the last switch is on.
- 6 comes before the limits and the lift. With it off nothing ever sets the amount of a round back, so once the batches used up the limit of the round every later batch is refused. It does nothing yet when it is switched on: it decides no round while the staff stop is in force or a limit is missing.
- After the lift read whether the newest clean check of each instance of money-service decided a round. An empty `payout_round_id` on a row that ended after the lift names an instance that runs with 6 off, or a check that has not published its round yet, which the check after it does. One instance runs each check, so wait until every instance has a row that ended after the lift. An instance that is gone keeps its old row:

  ```sql
  SELECT DISTINCT ON (instance) instance, run_id, ended_at, payout_round_id
  FROM ledger_reconciliation_run
  WHERE reason = 'SCHEDULED' AND result = 'PASS'
  ORDER BY instance, run_id DESC;
  ```

- After 6 come the limits, which are [approved only under the stop](payout-budget-limits.md) and by the owner. Without a limit no batch is granted.
- The lift of the stop is the last step, after [the merchant reconciliation](merchant-reconciliation.md) and the [check of the payments against the ledger](payments-against-the-ledger.md) were read once more. The first run of the job after it sends the batches.
- Going back is [a stop](#stop-the-batches-once-they-are-on), not the old sender.

### Stop the batches once they are on

No release from 0.23.0 on has an old sender to turn on, and [an instance of 0.22.0 is not started again](release-flow.md#the-oldest-release-to-go-back-to), [decision 0320](../decisions/0320-an-environment-on-0-23-0-does-not-go-back-to-the-old-payouts.md). A fault of the batches is answered by one of these, the first that is enough:

| What | How | What it holds back | What goes on |
| --- | --- | --- | --- |
| Stop every payout | `POST /settlement/payout-stop` without a merchant, as a settlement manager, see [the stop](payout-stop.md#stop) | Every new grant of the ledger, so no batch is sent. A run ends as `PAYOUTS_STOPPED` | The batches the bank already has are followed and booked. Payments, refunds and top-ups |
| Stop one merchant | The same request with the merchant | The batches of that merchant | Every other merchant |
| Pause the job | Pause `pay-merchants-by-batch` on the Scheduled jobs page, as an admin, for seven days at most, see [the payouts of the merchants](scheduled-jobs.md#the-payouts-of-the-merchants) | New batches, and the settling of the payments of a batch that moved | What is at the bank already. A pause has no alert, so name it in the incident |
| A corrected release | Roll it out under the stop of every payout, then lift the stop | Nothing by itself | The first run after the lift sends what waited, without a person |

- Start with the stop of every payout when it is not clear what is wrong. The ledger enforces a stop for every instance at once, also for one that still runs an older value. A value is read by each instance when it starts.
- Money is not lost by any of them. A payment that was not paid out stays `PAID`, what the merchant is owed stays in the ledger, and the Payout batches page [names why each merchant waits](#why-a-merchant-waits). Under a stop of every payout no row of a wait is written, and `GET /settlement/payout-stop` names the stop.
- The limits are no stop: a limit is [changed only under the stop](payout-budget-limits.md) and by two people.
- While the switches of money-service and banking-service exist, the batches can also be turned off by value: stop every payout first, then switch off in the opposite order of [the table](#the-order-of-the-switches), 6 first and only while `deciding_run_id` of `payout_control` is empty. A round that is being decided when 6 goes off keeps the payouts held, and nothing ends that hold. This turns the batches off, and the merchants are not paid until the batches are on again.

### The closure of the old sender at the bank

banking-service refuses a payout of the old sender, a request id that starts with `settlement-`, once `old_payout_sender_closure` has its row, see [its states](../flow-states.md#the-closure-of-the-old-payout-sender). The closure of the old payouts, a request of an earlier candidate of 0.23.0, wrote the row as its second step. Payment-service of 0.23.0 does not write it and sends no such payout, decision [0323](../decisions/0323-the-sender-of-one-payout-for-each-payment-is-deleted.md), so a database that never ran such a candidate has no row and needs none.

```sql
SELECT closed_at, staff, reason_code, reference, service, refused, last_refused_at, last_refused_request_id
FROM old_payout_sender_closure;
```

No row means the old sender is open. After the closure `refused` counts the payouts that were turned away. A count that still grows names a sender that was not stopped: find it by `last_refused_request_id`, whose number after `settlement-` is the payment.

The row is never deleted.

A payout account is designated and changed with or without the row since 0.23.0: [the first designation](../api-contract.md#post-bankingpayout-accountsmerchantiddesignation) and [the change](../api-contract.md#put-bankingpayout-accountsmerchantid) no longer wait for it, decision [0323](../decisions/0323-the-sender-of-one-payout-for-each-payment-is-deleted.md).

A payout that was `PENDING` at the closure keeps its row and is not sent again: the request answers 403 and counts as refused, also when the bank moved the money before and the answer was lost. Inquire with its request id. The inquiry settles it by what the bank holds, and the transfer moved at most once.

### After a restore of a database

A backup of banking-service from before the closure brings the old sender back open, while the ledger stays closed. The restored database has no row of `old_payout_sender_closure`, no payout account, no attempt of a batch and no record of a transfer that was made after the backup. Nothing in 0.23.0 writes the row of the closure again.

What holds meanwhile:

- No instance of 0.23.0 sends a payout of one payment, a request id that starts with `settlement-`, so the open sender has nobody that asks it. An instance of 0.22.0 would, which is one more reason that [none is started again](release-flow.md#the-oldest-release-to-go-back-to).
- A batch that left before the restore is not sent again. `POST /banking/payout-batches/{batchId}/prepare` answers 409 and the inquiry 404 until an account is designated and its two banking days passed. After that banking-service asks the bank under the request id of the batch before it sends, finds the transfer and keeps it as a movement to book.
- A payout account is designated and changed while the sender is open. Every merchant waits with `ACCOUNT_NOT_REGISTERED` until it has one again.

The order:

1. Stop every payout before banking-service takes traffic again, see [the stop](payout-stop.md), and read `GET /settlement/payout-stop`.
2. List what the restore lost. A batch that payment-service keeps as sent or unconfirmed after the time of the backup is a transfer to compare with the statement of the bank by a person. The inquiry does not replace the comparison: banking-service answers `NO_TRANSFER` for a request whose row the restore took, which says nothing of the money.
3. Designate the payout accounts again. A merchant whose row of `first_payout_account` is open is designated by the next run. A merchant whose row already ended as `DESIGNATED` is not asked again by the job, by the seed or by the route of the merchant, and the change at the bank needs a designation: such a merchant has no route in this release and waits, see [the limits](../limitations.md). Every new designation waits its two banking days again.
4. Read the batches that were open at the incident on the Payout batches page. A batch whose transfer the bank holds is booked by the next run after its account is eligible. A batch the bank does not know leaves only by a new grant of the ledger.
5. Lift the stop when [the merchant reconciliation](merchant-reconciliation.md) and the [check of the payments against the ledger](payments-against-the-ledger.md) agree, and no transfer of step 2 is open.

With the bank that this repository runs, the records of the bank are tables of the same database and go back with it. A transfer that left after the backup is then unknown to everyone, and a batch leaves again by a new grant. No test and no rehearsal with this bank shows what a real bank answers, so step 2 compares with the statement.

A restore of money-service loses the closure of the single grant, the handovers and the batches of after the backup. Follow [a payout control after a recovery](payout-control-incarnation.md) first: nothing is paid before its adoption. Nothing in 0.23.0 closes the single grant again, and no instance of 0.23.0 asks for a grant of one payment. A payout that an earlier candidate of 0.23.0 handed over after the backup is in no batch of the restored ledger, and the payments of it that 0.23.0 keeps are in `payout_preparation` with `batch_source` `HANDOVER`: list them and bring them to the owner. No test restores the database of money-service or of payment-service.

### The seed of the payout accounts

A merchant admitted by a release before 0.23.0 can be without a row of `first_payout_account`, so nothing designates its payout account and no batch pays it. The seed writes those rows from the funding account each merchant is paid to at that moment, see [the route](../api-contract.md#post-paymentpayout-accountsseed) and [the states](../flow-states.md#the-first-payout-account-of-a-merchant). [The preview](../api-contract.md#get-paymentpayout-accountspreview) says which merchants can be moved. The seed is the only way such a merchant gets a first payout account without naming one itself, so the two routes stay and no switch turns them off, decision [0323](../decisions/0323-the-sender-of-one-payout-for-each-payment-is-deleted.md). The order:

1. Stop every payout, see [the stop](payout-stop.md): a merchant could change its funding account between the seed and a batch.
2. Switch `BANKING_PAYOUT_ACCOUNTS` on and roll banking-service out, see [the order of the switches](#the-order-of-the-switches). An instance of banking-service with its switch off has no route for a payout account, so a designation that reaches it answers 404 and the row stays open for the next run of the job.
3. Send `POST /payment/payout-accounts/seed` with one `runId` page by page, each with the `nextAfter` of the page before, until `nextAfter` is null. Add up `fixed`, `refused`, `skipped` and `notedBefore`.
4. Send every page once more. This run fixes what the first skipped. Repeat until a whole run answers `fixed` 0 and `skipped` 0 on every page.
5. Check that no admitted merchant is without a row. The query has to answer no row:

```sql
SELECT merchant_admission.merchant_id FROM merchant_admission
WHERE NOT EXISTS (SELECT 1 FROM first_payout_account f WHERE f.merchant_id = merchant_admission.merchant_id);
```

The rows of the seed, and what became of them:

```sql
SELECT seed_run, staff, reason_code, reference, outcome, last_answer, count(*)
FROM first_payout_account WHERE source = 'SEED' GROUP BY 1, 2, 3, 4, 5, 6;
```

- `outcome` null is a row the job `designate-first-payout-accounts` still hands to banking-service, once a minute.
- `REFUSED` is final for the job. `NO_FUNDING_ACCOUNT` is a merchant without a valid funding account, and any other reason is what banking-service said about the registered account. Each of these merchants has to [name its payout account itself](../api-contract.md#put-merchantsmerchantidpayout-account), and is not paid by a batch until it did and the two banking days passed. Tell them before the payouts run again. The seed never takes another account in its place.
- A payout account waits two banking days after it was designated, so the first batch of a seeded merchant leaves after them.

A refused merchant whose own request for a first payout account has no known end, because the answer of banking-service was lost or payment-service stopped, keeps `merchant_asks_open` above 0. The job reads banking-service for each of them once a minute, designates nothing, and ends the row when the merchant has a payout account. The rows it has not ended:

```sql
SELECT merchant_id, last_answer, merchant_asks_open, merchant_asked_at
FROM first_payout_account WHERE merchant_asks_open > 0 ORDER BY merchant_asked_at;
```

- A row that stays here over several runs is a merchant banking-service holds no payout account for, or does not answer about. Compare with [`GET /banking/payout-accounts/{merchantId}`](../api-contract.md#get-bankingpayout-accountsmerchantid): 404 `PAYOUT_ACCOUNT_NOT_DESIGNATED` means that the request was not kept, and the merchant sends an account again. Nothing is to be done for the row itself, and no account is named in the place of the merchant.
- The row leaves the list when the merchant names an account that is kept.

### The closure of the single grant at the ledger

money-service grants no payout of one payment once `single_payout_grant_closure` has its row, see [its states](../flow-states.md#the-closure-of-the-single-grant). The closure of the old payouts, a request of an earlier candidate of 0.23.0, wrote the row as its first step. Payment-service of 0.23.0 does not write it and asks for no grant of one payment, decision [0323](../decisions/0323-the-sender-of-one-payout-for-each-payment-is-deleted.md).

```sql
SELECT closed_at, staff, reason_code, reference, service, refused, last_refused_at, last_refused_attempt_key
FROM single_payout_grant_closure;
```

No row means the single grant is open. It is also refused without the row while `payout_total_limit` has a row or the budget of the round is missing, so a refusal alone does not show the closure. After the closure `refused` counts what was turned away, and a count that grows names a sender of one payment that still runs, by its attempt key. The row is never deleted, and a release from before money migration `0111` does not read it: keep its instances stopped.

### The handover of a payout at the ledger

A payout of the old sender whose attempts were all proved not sent was handed over by an earlier candidate of 0.23.0 with `POST /ledger/payout-batches/handovers`, which payment-service of 0.23.0 does not send, see [the route](../api-contract.md#post-ledgerpayout-batcheshandovers) and [its states](../flow-states.md#the-handover-of-a-payout-to-the-batches). It answers only after the closure of the single grant and while the payouts are stopped.

```sql
SELECT payment_id, merchant_id, sent, attempts, run_id, staff, reason_code, reference, handed_over_at
FROM payout_handover ORDER BY handed_over_at;
```

A refusal writes nothing and names its reason. `HAS_A_GRANT`, `SETTLED`, `CLAIMED_AS_PAID_TWICE`, `COMMAND_DIFFERS` and `OF_ANOTHER_INCARNATION` are payouts the batches would stop on, so they stayed with the old sender for a person to decide, and [0.23.0 starts only after each ended](old-payouts-before-0-23-0.md). A handover cannot be taken back: the row of `payout_batch_input` stays.

### Why a merchant waits

The Payout batches page of the admin console lists the merchants that wait with the reason in words, since when and who has to act, and next to them each batch with its steps. The one action of the page [checks a stopped batch again](scheduled-jobs.md#check-a-stopped-batch-again). The rows behind it:

`SELECT merchant_id, reason, since, amount, waits_for, noted_at FROM payout_batch_wait ORDER BY since` in the database of payment-service lists every merchant that has something to be paid and was not paid in the last run. `noted_at` is the last run that found the reason, and `waits_for` the batch of `LAST_BATCH_UNFINISHED` and of `BATCH_BEING_MADE`.

| `reason` | What ends it |
| --- | --- |
| `HOLIDAYS_NOT_LISTED` | A release with [the holidays of the year](bank-holidays.md) |
| `BLOCKED` | The lift of the stop of the merchant or of all payouts |
| `OPEN_BATCH` | The end of the batch before, which only the bank can prove |
| `LAST_BATCH_UNFINISHED` | The job of money-service confirms, reverses or releases the last payment of the batch in `waits_for`, see [its runs](scheduled-jobs.md#the-payments-of-the-payout-batches) |
| `BATCH_BEING_MADE` | Nothing is wrong. The ledger closed the target of the batch in `waits_for` at `since`, and its job [makes the batch](../flow-states.md#the-draft-of-a-batch) within about a minute. The next run sends it. When the reason stays longer than two runs, look at [the job](scheduled-jobs.md#the-payments-of-the-payout-batches) |
| `DRAFT_STOPPED` | A [check](scheduled-jobs.md#check-a-stopped-batch-again) once the cause is gone. A payment of the draft is not as the ledger recorded it. `stopped_because` and `stopped_at_payment` of `payout_batch_draft` in the database of money-service say which |
| `TOO_MANY_PAYMENTS` | Nothing yet. The merchant has more than 10,000 payments that are in no batch, with those that are not recorded yet, and each later payment adds one |
| `PAYOUTS_NOT_RECORDED` | An answer of money-service to every payout that was asked. The next run asks again |
| `LEDGER_NOT_ANSWERED` | An answer of money-service that agrees with the batch kept here. An `ERROR` in the log means that it did not agree |
| `ACCOUNT_NOT_REGISTERED` | The first designation of a [payout account](../api-contract.md#get-bankingpayout-accountsmerchantid). A registered bank account alone does not end it |
| `ACCOUNT_NOT_ANSWERED` | banking-service answers |
| `BALANCE_NEGATIVE` | Sales that cover what the merchant owes |
| `RETURN_NOT_ON_THE_STATEMENT` | The statement of the day the bank booked the return. The bank sent a batch of the merchant back, and the ledger sends that money again only after one line of a statement agrees. When the statement was taken and the reason stays, open the returned batch on the Payout batches page: its last step says what the statement shows, and a line the bank changed is under the cash differences. Nobody approves the second transfer |
| `NEW_ACCOUNT_NEEDED` | The merchant changes its payout account. After a return it has to be another account than the one the money came back from, see [money that came back](../flow-states.md#money-that-came-back-leaves-again). `account_id` of the row is the account that is not paid to, and the merchant reads it as `newPayoutAccountNeeded` of [`GET /merchants/{merchantId}`](../api-contract.md#get-merchantsmerchantid) |
| Any other | Told by money-service, see [the table](../api-contract.md#post-ledgerpayout-batches) |

The stop of every merchant writes no row. The run ends as `PAYOUTS_STOPPED` then.

### How far a merchant is

Every step is in the rows, also while a run goes on and after one died. This counts the payments of today for each merchant that has no batch for them yet:

```sql
SELECT franchise_id AS merchant_id,
       count(*) FILTER (WHERE payout_owed IS NULL) AS to_be_quoted,
       count(*) FILTER (WHERE payout_owed IS NOT NULL AND payout_posted_at IS NULL AND settlement_hold IS NULL) AS without_an_answer,
       count(*) FILTER (WHERE payout_posted_at IS NOT NULL) AS recorded,
       count(*) FILTER (WHERE payout_posted_at IS NULL AND settlement_hold IS NOT NULL) AS refused_by_the_ledger
FROM payment
WHERE payment_status = 'PAID'
  AND approved_at < date_trunc('day', now() AT TIME ZONE 'Asia/Tokyo') AT TIME ZONE 'Asia/Tokyo'
  AND NOT EXISTS (SELECT 1 FROM payout_batch_payment JOIN payout_batch USING (batch_id)
                  WHERE payout_batch_payment.payment_id = payment.payment_id
                    AND (outcome IS NULL OR outcome = 'MOVED'))
GROUP BY franchise_id ORDER BY franchise_id;
```

Once there is a batch, its row says how many payments are linked and settled: `SELECT merchant_id, payout_day, payments, linked_payments, linked_at, outcome, settled_payments, settled_at, return_number FROM payout_batch ORDER BY payout_day DESC, merchant_id`.

For an isolated cancellation rehearsal, keep senders stopped while applying money migrations 0085 and 0087 after 0084 and banking migrations 0023 and 0026. Migration 0087 records every closing there is as `CANCELLED`, and a ledger instance built before it cannot record a closing afterwards, so replace every ledger instance before the banking worker delivers. Upgrade the ledger receiver before the banking worker. Isolate old writers. Never convert an existing unverified cancellation into a release by hand. Keep operating switches off and limits at zero.

Use a synthetic batch whose processing transfer the simulated bank has definitively cancelled, or one to an account the simulated bank refuses. Inquire with its `batchId`. Check the `kind`, the number and `of_the_account` in `payout_batch_delivery` and the control incarnation and revision of the reservation in `payout_batch_attempt`. A lost reply leaves the same row due. A `HOLD` requires reconciliation. On rollback stop delivery and keep all rows. Before restarting any writer, reconcile pending, held and previously acknowledged batches against bank evidence and ledger usage.

Without simulation the [preparation route](../api-contract.md#post-bankingpayout-batchesprepare) is granted a reservation without a bank call. The reservation stays open and counts as unresolved. A later request for the same batch sends it once simulation is on, the stop is lifted and the bank has no record of the key, so close such a reservation or expect that send before the stop is lifted. Banking-service of 0.23.0 does not send under a grant of a ledger of 0.22.0, which does not name the revision of the reservation. Preserve legacy permits so that the drain and denial probes can account for earlier requests. Use the isolated route with synthetic attempts when exercising the new grant contract. See [0228](../decisions/archive/0.22.0/0228-bankings-first-dispatch-grant-keeps-the-original-control-version.md).

Before enabling a sender, check that the statement matcher compares the bank transaction number with the [confirmed movement](../testing.md#models) in the same snapshot. Rehearse a correction that replaces transaction 100 with 101 under the same request and amount before the first match. The payout must stay unresolved. The reservation key alone cannot establish that match. Keep dispatch off until this check passes. The [payout matching tests](../../backend/services/money-service/tests/cash_pass/payouts.rs) play that correction on fixture rows, [0230](../decisions/archive/0.22.0/0230-a-reserved-payout-is-matched-only-with-the-line-its-receipt-names.md). They do not replace the rehearsal in the environment.

A hold that reaches the ledger after the statement matcher closed the payout changes neither the match nor the result of its day. Decide again how the matcher treats such a hold before enabling a sender or the delivery of payout evidence.

Keep `BANKING_DELIVER_PAYOUT_EVIDENCE=false` in Compose and all clusters until the cutover reaches that switch in [the order of the switches](#the-order-of-the-switches). Before that, test the worker only with synthetic evidence and a simulated ledger. It cannot ask a bank to move money. Verify that a new `LANDED` observation and its delivery record commit together. Inventory earlier observations without delivery records before any rollout. A migration does not authorize sending historical evidence. Check the receiving version and service identity on every replica first.

Read `payout_batch_delivery` by batch, see [its states](../flow-states.md#a-batch-of-payouts-at-the-bank). Another instance can claim a row without `acknowledged_at` once `due_at` has passed. Compare the original transaction and amount with the ledger after an unknown reply. An acknowledged row records acceptance at that time, and a later contradiction adds a `HOLD`. Leave a held batch unresolved and reconcile the original confirmation, bank observations, any return and the statement. A conflicting observation during delivery can arrive after the ledger committed. A hold cannot reverse that entry. Never delete a hold, create another attempt or release a limit to make a retry succeed.

A committed movement frees unresolved capacity in money-service. Its charge for the original round stays in place. A hold in the ledger counts the reservation as unresolved again, even in a later round. Until the ledger commits the [hold](../api-contract.md#post-ledgerpayoutsevidence-holds), another grant can consume that capacity. Count both reservations even if that exceeds a limit. Keep dispatch stopped and reconcile both attempts. See [0226](../decisions/archive/0.22.0/0226-banking-reports-conflicting-payout-evidence-to-the-ledger.md).

Keep delivery off until every ledger instance has money migration 0092 and its route for the evidence of a batch. A row that no receiver takes stays due, and nothing is lost.

### Held batches

Stuck only on the Payout batches page lists the held batches, the returned ones and the drafts that stopped. It says of a held batch whether the bank proved its end, whether the statement agrees and whether the work on its payments stopped. This query lists each held batch of the ledger with its reason and its start:

```sql
SELECT b.merchant_id, b.batch_id, b.amount, b.closed_as, e.hold_number, e.held_because, e.told_kind, e.told_number, e.told_hold, e.recorded_at
FROM payout_batch_evidence e JOIN payout_batch b USING (batch_id)
WHERE e.kind = 'HOLD' AND e.ended_at IS NULL ORDER BY e.recorded_at;
```

The merchant gets no batch and no grant meanwhile, and the amount stays unresolved. A movement or a return the bank proves is booked beside the hold. A hold for `PAYOUTS_DO_NOT_MATCH` ends when [a check of the stopped work](scheduled-jobs.md#check-a-stopped-batch-again) finds every payment as recorded. For every other reason compare the bank, and for a stopped work beside it do both. Compare the batch with `payout_batch_bank_evidence` and `payout_batch_delivery` of banking-service and with the statement of the bank. A row with `ended_at` is a hold that is over, `ended_because` says how: `CHECKED_AGAIN` with the check in `ended_by_recheck`, `TAKEN_OVER_BY_THE_BANK` when a hold for what the bank said took its place, or `RELEASED` with the request in `ended_by_release`. Do not delete the row and do not change the usage by hand.

To release the holds for what the bank said:

1. Open the batch on the Payout batches page. Under Release of the holds it lists what the ledger cannot prove yet. A movement or a return has to agree with one line of a statement that the bank did not change afterwards. For a refused or cancelled batch every statement from the day of the grant through the second banking day after the later of the grant and the last hold has to be taken, and none may name the transfer. The page names that day. A batch of which the bank sent money back cannot be released before the ledger booked the return of the whole amount, and not at all when more came back than that one return, and no action finishes such a batch yet. A stopped record of the payments is [checked again](scheduled-jobs.md#check-a-stopped-batch-again) first. Nothing on the page writes a fact of the bank: mend the statement or the evidence at its source.
2. As an operator press Release the holds and give the reason. The request names the last hold you saw.
3. Another staff member approves it on the Approvals page, under Wallets and the ledger. The ledger checks everything again then. When a hold came meanwhile or a line changed, the approval ends as overtaken, the batch stays held and step 1 begins again.

A batch that is still open, because the bank never proved how its transfer ended, shows `OUTCOME_NOT_PROVEN` there. To close it as cancelled:

1. Make sure with the bank that the transfer did not arrive. Then, as an operator, press Ask the bank to cancel under Cancel at the bank and give the reason. banking-service asks the bank under the request id of the batch and keeps the answer. From then on the batch is held, whatever the bank answered, and it no longer ends by itself as refused or cancelled.
2. Read the answer. Only an answer that the transfer is cancelled or was refused, for the record of this very transfer and with no money moved, confirms the cancel, and the page then names the bank number. No answer, a transfer the bank still processes and one the bank does not know confirm nothing: ask again later. Asking twice does no harm.
3. Wait for the statements. Release of the holds lists what is missing and names the day of the last statement, the second banking day after the last hold. A line of the transfer on any of them keeps the batch open.
4. Press Close the batch as cancelled and give the reason. Another staff member approves it on the Approvals page. The ledger checks all of it again, and an answer of the bank or a statement that changed meanwhile ends the approval as overtaken.

The payments of a closed batch are in the batch of the next payout day. If the transfer shows up after the close, in an answer of the bank or on a statement, the batch is held again and its merchant gets no further batch: reconcile it with the bank at once, because the same payments may have been paid a second time. The requests to the bank are in the database of banking-service:

```sql
SELECT cancel_id, staff, reason_code, reason, answer, cancelled_number, asked_at
FROM payout_batch_cancel_request WHERE batch_id = '<batch id>' ORDER BY cancel_id;
```

A release sends no money. The amount leaves what is unresolved, payment-service settles what is left of the batch in its next run, and the merchant is in the ordinary batch of the next payout day. `payout_batch_hold_release` keeps each request with its approval:

```sql
SELECT r.release_id, r.approval_id, r.through_hold, r.closes_as, r.asked_at, a.status, a.requested_by, a.outcome
FROM payout_batch_hold_release r JOIN approval_request a ON a.approval_id = r.approval_id
WHERE r.batch_id = '<batch id>' ORDER BY r.release_id;
```

banking-service numbers its own holds in `payout_batch_delivery.hold_number`, with the cause in `held_because`. It does not hear of a release, and a state of the records of the bank it held once makes no second hold. When the records change again, it sends a hold with the next number and the batch is held again.

To stop delivery, keep the switch off and wait for in-flight requests to finish. Preserve the delivery rows and inspect outstanding attempts before rolling back. Review all outstanding holds before any restart. A banking-service of 0.22.0 reads none of the batch tables.

An unknown outcome requires inquiry. A later return or hold can cause a conflict even after a successful commit. Preserve the original evidence and never resend the batch on that basis.

Bind observations to the same rehearsal run and recorded identities. Hold on missing evidence, a changed incarnation or digest, or an unexpected effect. Keep payouts closed at the end of the rehearsal.

The [isolated database test](../testing.md#isolated-payout-writer-cutover) exercises the database role and session checks in Move rights. Include inherited role memberships when removing write access and confirm that the targeted sessions have ended. See [PostgreSQL 18 role grants](https://www.postgresql.org/docs/18/sql-grant.html) and [session termination](https://www.postgresql.org/docs/18/functions-admin.html#FUNCTIONS-ADMIN-SIGNAL).

The isolated rehearsal in [#733](https://github.com/chrysaor/jaypay-rs/issues/733) verified denial for the previous release with synthetic accounts. Before enabling the sender in [#731](https://github.com/chrysaor/jaypay-rs/issues/731), repeat the checks with the identities and network paths of the target environment. The current Dev services share database identities across releases, and the bank runs as an in-process stand-in. The finite model cannot demonstrate actual old-image refusal or real bank credential revocation.
