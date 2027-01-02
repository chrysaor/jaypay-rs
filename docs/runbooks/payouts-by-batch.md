# The payouts by batch

A merchant is paid once a banking day by one transfer for all its payments, decision [0291](../decisions/archive/0.23.0/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md), and in no other way, decision [0325](../decisions/archive/0.23.0/0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md). This page is for the operator: what has to be there before a merchant is paid, the order of the rollout of 0.23.0, how to stop, why a merchant waits, and what to do with a held batch. The states are in [flow-states](../flow-states.md#batches-of-the-payouts).

The release sends no money by itself. A batch leaves for a merchant only when all of these hold:

- The merchant [was admitted](../api-contract.md#put-merchantsmerchantidadmission) and is switched on.
- Its payout account is designated and two banking days have passed since.
- [A total limit and a largest batch](payout-budget-limits.md) above zero were approved, and the round has room.
- [No stop](payout-stop.md) is in force, the ledger reconciles and the job [is not paused](scheduled-jobs.md#the-payouts-of-the-merchants).

## What the services need to pay by batch

No switch is left at banking-service, money-service and remittance-service, decision [0325](../decisions/archive/0.23.0/0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md): the routes of the batches, of the payout accounts and of the proofs are always there, the ledger opens a round at the end of each clean reconciliation, and banking-service delivers what the bank did with a batch.

The routes take a caller by its token alone, so the services prove their names, `SERVICE_IDENTITY` `proven`, and a caller whose name is only declared gets 403. `deploy/envs` and `infra/docker/compose.yaml` [prove them](compose-identity.md). banking-service does not start without `SERVICE_REMITTANCE_URL`. `make verify STEPS=charts` fails on a file where payment-service, money-service, banking-service or remittance-service only declares its name, where banking-service has no address of remittance-service, and where payment-service is deployed without one of the three, `scripts/verify/payouts_by_batch.py`.

## A new database pays nobody at first

payment-service has the first payout account of a merchant designated after its admission, and banking-service pays to an account only two banking days after its designation. So on a stack that `make up` or a first rollout starts from nothing:

- A paid payment stays `PAID`. No payout of one payment exists, and no batch is made before the account is eligible and a limit is approved.
- The merchant page shows the payout account as waiting until the job `designate-first-payout-accounts` designated it, and as designated and not paid to yet after that.
- From 09:00 of the payout day the Payout batches page lists the merchant with why it waits, and an hour later `PaidPaymentNotPaidOut` fires and stays. It is true: the merchants are not paid.
- `make smoke` and `make seed` approve no limit. [The limits](payout-budget-limits.md) start at 0, and a limit above zero is approved by two people each time.

**The bank.** banking-service has one bank, the simulated one, which also answers the top-ups and the transfers of the members. A granted batch is booked in that simulation, so no real money moves in any environment of this repository, `prod` among them. [The limits](../limitations.md#banking-service) name the one place to change when a real bank is connected.

## The order of the rollout

**An environment that holds payments** comes to 0.23.0 in [the order of the upgrade](old-payouts-before-0-23-0.md#the-order-of-the-upgrade), of which this section is one step. It begins only after the old payouts ended: payment-service of 0.23.0 does not start on a database where one is open. Every service stays on 0.22.0 until then, because money-service of 0.23.0 no longer records or confirms a payout of one payment and banking-service of 0.23.0 no longer takes its transfer. Roll 0.23.0 out under the stop of every payout, one service after the other, and check every instance, not the service:

| # | Service | What it brings | Check on every instance |
| --- | --- | --- | --- |
| 1 | remittance-service | The proof of a transfer of a member, which banking-service asks for from 3 on | `POST /remittance/transfer-proof` is no 404 |
| 2 | money-service | The routes of the batches and the grants, and the reconciliation that opens a round | `POST /ledger/payout-batches/readiness` is no 404 |
| 3 | banking-service | The payout accounts, the preparation of a batch and the delivery of what the bank did with it. A transfer is taken from remittance-service only | A read of a payout account is no 404 without a body, and one remittance of a member goes through |
| 4 | payment-service | The job of the batches, after [the start read what the old sender left](old-payouts-before-0-23-0.md#what-the-start-does) | The instance started |

- 1 comes before 3 because banking-service asks remittance-service for the proof of every transfer of a member, and one that gets none leaves the remittance in `TRANSFERRING`.
- An instance of payment-service 0.22.0 that still runs beside 2 and 3 pays nobody: money-service answers 404 to the record of its payout, which it reads as no answer, so it writes no attempt and asks again at its next run, and banking-service answers 403 to a transfer it still sends for a payout recorded before. Nothing is recorded, stored or sent for either. A confirmation of a payout the bank answered for gets 404 too and is never recorded, which is why the old payouts end first.
- An instance of banking-service 0.22.0 has no route for a payout account, so a designation that reaches it answers 404 and stays open for the next run of the job.
- A read of a proof and the remittance that waits for it take one place each at remittance-service, so an instance with `WORK_AT_ONCE` 1 cannot serve both. At saturation the read gets 503 `SERVICE_BUSY` and the remittance stays in `TRANSFERRING`. Inquire with its original key once there is room. It is debited and transferred once. Never write an approval by hand.
- Payment-service runs the job of the batches in every instance. While money-service or banking-service of 0.22.0 answers 404 for a route of the batches or of the payout accounts, a run ends before it makes a batch and sends nothing, which `tests/old_sender_is_gone.rs` of payment-service keeps, and the payments stay `PAID`.

What comes after the last service, the merchants, their accounts, the limits, the last reads and the lift, is in [the order of the upgrade](old-payouts-before-0-23-0.md#the-order-of-the-upgrade). Going back is [a stop](#stop-the-batches), not the old sender.

### The order of the rollout to 0.24.0

Roll payment-service out before money-service. Before a batch is sent, money-service asks for a reading of the ledger of the last 300 seconds. payment-service 0.24.0 asks for that reading itself before it moves money. payment-service 0.23.0 looks after the batches an earlier run left open before it reads the ledger, and it could rely on the reading of every minute, which money-service 0.24.0 makes every 30 minutes. Beside that money-service such a batch waits for a run that comes soon after a scheduled reading, up to 30 minutes. It is late and not lost, and nothing is sent twice. payment-service 0.24.0 beside money-service 0.23.0 reads the ledger once more in each run that moves money and is safe.

`make deploy-dev` and `make promote-prod` write the images of all services in one change, and Argo CD keeps no order between them. Rolled out that way, such a batch can wait only until the last instance of payment-service 0.23.0 is gone: the next run of 0.24.0 reads the ledger and sends it.

## The first batches after a lift

Under a stop of every payout no batch is granted. The first run of `pay-merchants-by-batch` after the lift asks again for every batch that waited, without a person, also after a round had no room.

A clean reconciliation of the ledger opens a round at its end, scheduled or asked for: the next round starts with what was granted while the ledger was read, see [the states](../flow-states.md#blocks-of-the-payouts). It opens no round while the staff stop is in force or a limit is missing, and nothing holds the payouts while it reads. Approve the limits only when no instance of money-service 0.23.0 is left: beside one, two limits of a round can be permitted, and the hold it writes under the stop refuses the approval with `no deciding run` until a clean reconciliation ends after the lift. Going back to 0.23.0 with limits approved needs the staff stop first, and the lift only when no instance of 0.24.0 is left. After the lift read the newest clean check of each instance of money-service. `payout_round_id` is the round it opened and `payout_round_carried` the amount that round began with. An empty `payout_round_id` on a row that ended after the lift names a check during which the control changed or another check opened the round, and the check after it opens the next. An instance that is gone keeps its old row:

```sql
SELECT DISTINCT ON (instance) instance, run_id, reason, ended_at, payout_round_id, payout_round_carried
FROM ledger_reconciliation_run
WHERE result = 'PASS'
ORDER BY instance, run_id DESC;
```

Then follow one batch on the Payout batches page to its end:

| What happened | At the bank | At the ledger |
| --- | --- | --- |
| The bank moved the money | One booking for the batch | One entry for the batch and one confirmation for each payment |
| The bank returned the whole amount | One more booking | One more entry for the batch and one reversal for each payment |

Check in the database of banking-service that no key of an attempt is also the key of an ordinary transfer. An ordinary request, inquiry or void with such a key answers 500 and asks the bank nothing:

```sql
SELECT count(*) FROM payout_batch_attempt attempt JOIN bank_transfer transfer ON transfer.request_id = attempt.attempt_key;
```

It has to be 0. When it is not, [stop every payout](payout-stop.md), keep both records and compare each with the statement of the bank. Do not retry under another key.

## Stop the batches

No value turns the batches off, decision [0325](../decisions/archive/0.23.0/0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md), and no release from 0.23.0 on has an old sender to turn on. [An instance of 0.22.0 is not started again](release-flow.md#the-oldest-release-to-go-back-to), decision [0320](../decisions/archive/0.23.0/0320-an-environment-on-0-23-0-does-not-go-back-to-the-old-payouts.md). A fault of the batches is answered by one of these, the first that is enough:

| What | How | What it holds back | What goes on |
| --- | --- | --- | --- |
| Stop every payout | `POST /settlement/payout-stop` without a merchant, as a settlement manager, see [the stop](payout-stop.md#stop) | Every new grant of the ledger, so no batch is sent. A run ends as `PAYOUTS_STOPPED` | The batches the bank already has are followed and booked. Payments, refunds and top-ups |
| Stop one merchant | The same request with the merchant | The batches of that merchant | Every other merchant |
| Pause the job | Pause `pay-merchants-by-batch` on the Scheduled jobs page, as an admin, for seven days at most, see [the payouts of the merchants](scheduled-jobs.md#the-payouts-of-the-merchants) | New batches, and the settling of the payments of a batch that moved | What is at the bank already. A pause has no alert, so name it in the incident |
| A corrected release | Roll it out under the stop of every payout, then lift the stop | Nothing by itself | The first run after the lift sends what waited, without a person |

- Start with the stop of every payout when it is not clear what is wrong. The ledger enforces a stop for every instance at once.
- Money is not lost by any of them. A payment that was not paid out stays `PAID`, what the merchant is owed stays in the ledger, and the Payout batches page [names why each merchant waits](#why-a-merchant-waits). Under a stop of every payout no row of a wait is written, and `GET /settlement/payout-stop` names the stop.
- The limits are no stop: a limit is [changed only under the stop](payout-budget-limits.md) and by two people.

## Why a merchant waits

The Payout batches page of the admin console lists the merchants that wait with the reason in words, since when and who has to act, and next to them each batch with its steps. From there an operator [checks a stopped batch again](scheduled-jobs.md#check-a-stopped-batch-again) and ends [a held batch](#held-batches). The rows behind it:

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
| `LIMIT_NOT_APPROVED`, `OVER_THE_MAXIMUM` | A larger [limit of the merchant](payout-budget-limits.md#one-person-changes-the-limit-of-a-merchant), which a settlement manager sets on the Payout limits page of the settlement site, or two people above the most one person may set |
| Any other | Told by money-service, see [the table](../api-contract.md#post-ledgerpayout-batches) |

The stop of every merchant writes no row. The run ends as `PAYOUTS_STOPPED` then.

A run that ends as `LEDGER_UNREAD` or `LEDGER_NOT_RECONCILED` writes no row for it either, and a merchant keeps the reason of the run before. The [reading of the ledger before the money moves](../flow-states.md#the-reading-before-the-money-moves) did not end or found a mismatch, so that run recorded nothing, made no batch and sent none:

- `LEDGER_UNREAD`: do nothing for one run. The next one reads again and pays. When it goes on, no reading that was asked for completes, which no alert names before `LedgerNotReconciled` after 40 minutes and `PaidPaymentNotPaidOut` after an hour, so follow [the reconciliation of the ledger](ledger-reconciliation.md): money-service does not complete a reading.
- `LEDGER_NOT_RECONCILED`: money-service stopped the payouts. Follow [the block of the ledger](payout-stop.md).

## How far a merchant is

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

## Held batches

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

An unknown outcome is asked about and never sent again. A return or a hold can come after the ledger took a movement: keep the evidence of before.

## What the bank did reaches the ledger

banking-service tells the ledger what the bank did with a batch, in every environment and without a switch, decision [0325](../decisions/archive/0.23.0/0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md). The worker cannot ask the bank to move money. Read `payout_batch_delivery` by batch, see [its states](../flow-states.md#a-batch-of-payouts-at-the-bank):

- A row without `acknowledged_at` is due at `due_at` and is sent again until the ledger answers. Another instance can take it. A lost answer leaves the same row due, and a row that no receiver takes stays due, so nothing is lost. Never delete a row.
- A row with `acknowledged_at` was taken at that time. A later contradiction adds a `HOLD`, and none reverses an entry of the ledger.
- A batch whose end is not known is asked about under its own key. Never send it again under another one.
- A movement the ledger took frees the unresolved amount and keeps the amount of its round. A hold counts the batch as unresolved again, also in a later round, see [the evidence of a batch](../api-contract.md#post-ledgerpayout-batchesevidence).
- A hold that reaches the ledger after a batch was matched with its line of the statement changes neither the match nor the result of that day.
- banking-service of 0.23.0 does not send under a grant of a ledger of 0.22.0, which does not name the revision of the reservation, [0228](../decisions/archive/0.22.0/0228-bankings-first-dispatch-grant-keeps-the-original-control-version.md).
- Stopping banking-service stops the delivery. Wait for the requests in flight and keep the rows.

## The seed of the payout accounts

An admission writes the row of `first_payout_account` that has the payout account of the merchant designated. A merchant of 0.22.0 has no admission and gets the row when it [applies again](../api-contract.md#put-merchantsmerchantidadmission), so an upgrade from 0.22.0 needs no seed. The seed is for an admitted merchant without the row, which only a candidate of 0.23.0 from before that row was always written can have left. This query of the database of payment-service lists such merchants. When it answers no row, stop reading here:

```sql
SELECT merchant_admission.merchant_id FROM merchant_admission
WHERE NOT EXISTS (SELECT 1 FROM first_payout_account f WHERE f.merchant_id = merchant_admission.merchant_id);
```

The seed writes the rows from the funding account each merchant has at that moment, see [the route](../api-contract.md#post-paymentpayout-accountsseed) and [the states](../flow-states.md#the-first-payout-account-of-a-merchant). [The preview](../api-contract.md#get-paymentpayout-accountspreview) says which merchants can be moved.

| Request | Path at the admin listener | Roles of the token |
| --- | --- | --- |
| The preview | `GET /api/payment/payment/payout-accounts/preview` | `admin` |
| The seed | `POST /api/payment/payment/payout-accounts/seed` | `admin` and `settlement-admin` |

- `admin` opens the route at the gateway, and `settlement-admin` is the role payment-service asks for, or it answers 403. No user of the local realm holds both, so give one staff member both roles for the seed and take one away after it.
- The console has no page for them. Send each with the access token of the staff member as `Authorization: Bearer`. The gateway takes the staff member from the token, removes every staff header a caller sends itself, and answers 401 or 403 before any service is asked. The customer site has neither route.

The order:

1. Stop every payout, see [the stop](payout-stop.md): a merchant could change its funding account between the seed and a batch.
2. Check that every instance of banking-service runs 0.23.0, see [the order of the rollout](#the-order-of-the-rollout).
3. Send `POST /payment/payout-accounts/seed` with one `runId` page by page, each with the `nextAfter` of the page before, until `nextAfter` is null. Add up `fixed`, `refused`, `skipped` and `notedBefore`.
4. Send every page once more. This run fixes what the first skipped. Repeat until a whole run answers `fixed` 0 and `skipped` 0 on every page.
5. Run the query above. It has to answer no row.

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

## After a restore of a database

The restored database of banking-service has no payout account, no attempt of a batch and no record of a transfer that was made after the backup.

What holds meanwhile:

- No instance of 0.23.0 sends a payout of one payment, a request id that starts with `settlement-`, and banking-service of 0.23.0 answers 403 to an instance of payment-service 0.22.0 that does. [None is started again](release-flow.md#the-oldest-release-to-go-back-to).
- A batch that left before the restore is not sent again. `POST /banking/payout-batches/{batchId}/prepare` answers 409 and the inquiry 404 until an account is designated and its two banking days passed. After that banking-service asks the bank under the request id of the batch before it sends, finds the transfer and keeps it as a movement to book.
- A payout account is designated and changed as on a new database. Every merchant waits with `ACCOUNT_NOT_REGISTERED` until it has one again.

The order:

1. Stop every payout before banking-service takes traffic again, see [the stop](payout-stop.md), and read `GET /settlement/payout-stop`.
2. List what the restore lost. A batch that payment-service keeps as sent or unconfirmed after the time of the backup is a transfer to compare with the statement of the bank by a person. The inquiry does not replace the comparison: banking-service answers `NO_TRANSFER` for a request whose row the restore took, which says nothing of the money.
3. Designate the payout accounts again. A merchant whose row of `first_payout_account` is open is designated by the next run. A merchant whose row already ended as `DESIGNATED` is not asked again by the job, by the seed or by the route of the merchant, and a change of the payout account needs a designation: such a merchant has no route in this release and waits, see [the limits](../limitations.md). Every new designation waits its two banking days again.
4. Read the batches that were open at the incident on the Payout batches page. A batch whose transfer the bank holds is booked by the next run after its account is eligible. A batch the bank does not know leaves only by a new grant of the ledger.
5. Lift the stop when [the merchant reconciliation](merchant-reconciliation.md) and the [check of the payments against the ledger](payments-against-the-ledger.md) agree, and no transfer of step 2 is open.

With the bank that this repository runs, the records of the bank are tables of the same database and go back with it. A transfer that left after the backup is then unknown to everyone, and a batch leaves again by a new grant. No test and no rehearsal with this bank shows what a real bank answers, so step 2 compares with the statement.

A restore of money-service loses the batches of after the backup. Follow [a payout control after a recovery](payout-control-incarnation.md) first: nothing is paid before its adoption. No instance of 0.23.0 asks for a grant of one payment, and the ledger gives none. A payout that an earlier candidate of 0.23.0 handed over after the backup is in no batch of the restored ledger, and the payments of it that 0.23.0 keeps are in `payout_preparation` with `batch_source` `HANDOVER`: list them and bring them to the owner. No test restores the database of money-service or of payment-service.
