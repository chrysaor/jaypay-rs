# Top-ups of wallet-service

A top-up that `POST /money/increase-eda` or `POST /wallet/top-ups` started runs as the saga `top-up` of wallet-service. The gateway sends the top-ups of the customer site there since the handover, see decision [0168](../decisions/archive/0.20.0/0168-the-gateway-sends-the-top-up-routes-to-wallet-service-and-money-service-starts-no-new-top-up.md). Its steps wait in `outlast_outbox` and its deadlines in `outlast_deadline` of the database `wallet`. The worker `watch-what-gave-up` reads both, see [../observability.md](../observability.md#metrics-of-wallet-service), and `OutboxMessageWaits`, `DeadlineOverdue` and `DeadlineFailed` fire with `service="wallet-service"`.

## Switch to the ledger claim

1. Verify the old money-service top-ups were retired and no recovery image needs the 0.21.0 legacy listing. Keep the retirement, copied top-ups and historical bank and ledger evidence for past incidents and repeats.
2. Pause new wallet top-ups at both entry points. Verify all instances see the pause, and check running sagas, outbox commands, deadlines, delayed retries and bank requests workers already picked up. Reconcile the bank outcomes and any unresolved charge before enabling the new path.
3. Deploy money-service with the claim before starting the wallet workers that use it. Stop the old wallet workers and prevent recovery from starting them again. An empty outbox alone does not prove a request cannot still reach the bank.
4. Resume admission once the claim is available and no old charge can still execute. On failure, pause admission and retain reconciliation for commands already issued. After the first claim, use a wallet image that understands the claim message and the persisted claim failure reason for recovery. An older wallet image can bypass the claim and cannot read that failure reason. Check the same conditions after restoring a backup before admitting new charges.

## A step waits, `OutboxMessageWaits`

1. Read the oldest steps: `SELECT kind, key, attempts, last_error, published_at FROM outlast_outbox ORDER BY published_at LIMIT 20`. `key` is the request id of the top-up.
2. `last_error` names the service the step calls: membership-service, banking-service or the ledger of money-service. Check that it runs and that its `callers.json` lets wallet-service call the route.
3. The dispatcher `top-up-steps` sends the step again once the service answers. Nothing else is needed.

## A deadline waits or gave up, `DeadlineOverdue` or `DeadlineFailed`

1. Read the deadline: `SELECT id, kind, payload, attempts, last_error, first_due_at, failed_at FROM outlast_deadline WHERE failed_at IS NOT NULL OR due_at < now() - interval '5 minutes'`.
2. Read the state of its top-up: `SELECT state FROM outlast_saga WHERE kind = 'top-up' AND id = $1` with the request id of the payload.
3. Fix what `last_error` names. A deadline that can still run is tried again by the worker `top-up-deadlines`.
4. A deadline that used all its attempts does not run again by itself, and wallet-service has no action for a person to run it again yet, see [../limitations.md](../limitations.md#wallet-service). Settle the top-up with the bank and the ledger by hand, keep the reference, and report the request id.

## A step on the ledger whose answer was lost

The saga takes the result of a credit, a hold or a release from the answer of the ledger, or from the fact of its entry on `jaypay.ledger.entries`, whichever comes first, see [../flow-states.md](../flow-states.md#how-wallet-service-reads-the-facts-of-the-ledger). A top-up whose answer was lost moves on once the fact arrives, and the step that still waits in `outlast_outbox` changes nothing when it is answered later.

1. Check that the fact arrived: `SELECT message_id, received_at FROM outlast_inbox WHERE consumer = 'ledger-entries' ORDER BY received_at DESC LIMIT 20`. `message_id` is the id of the event, which money-service keeps in `ledger_fact` with the key of the entry.
2. A top-up that waits for a void is moved only by the answer, because a void posts no entry. Follow the step above.
3. The log line "An entry of the ledger names a top-up with another amount or member, so it moves nothing" names a fact whose amount or member differs from the top-up of its `requestId`. The top-up waits for the answer. Compare the entry in the journal of money-service with the order in `outlast_saga`, and report the request id.

## A record of the facts of the ledger is parked, `KafkaRecordParked`

`KafkaRecordParked` with `service="wallet-service"` names a record of `jaypay.ledger.entries` that wallet-service did not take: one it cannot read, or one PostgreSQL did not take after 8 tries. The gateway does not route the parked records of wallet-service, so call them on the service, on port 8080 of a pod of wallet-service in a cluster or of its container in Compose, with the header `X-JayPay-Staff` naming you.

1. List them: `GET /wallet/parked-records`. The row names the error.
2. Fix the cause, then `POST /wallet/parked-records/{topic}/{partition}/{offset}/process-again` with `reasonCode`, `reason` and, where there is one, `reference`. A fact taken before moves nothing again.
3. A record that is no fact of the ledger, or one that no top-up waits for, is closed with `POST /wallet/parked-records/{topic}/{partition}/{offset}/close` and the same fields. See [../api-contract.md](../api-contract.md#wallet-service).

## The retirement of the old top-ups that wallet-service keeps

wallet-service does not read the retirement of the top-ups money-service started any more. The rows of `top_up` with `copied_status` that the copy of 0.20.0 and 0.21.0 wrote stay and answer the list of a member and a repeated `requestId`. A new `requestId` is asked of the ledger before the bank is charged.

1. 503 `OLD_TOP_UP_NOT_CONFIRMED` with the message "Whether the ledger used this requestId could not be checked" and the log line "money-service did not say whether the ledger used a requestId, so the top-up was not started": [`GET /ledger/request-ids/{requestId}`](../api-contract.md#get-ledgerrequest-idsrequestid) did not answer, or answered `UNKNOWN` or `CONTRADICTORY` for that `requestId`. Check that money-service runs, that its `callers.json` lets wallet-service call the route and that the NetworkPolicy lets wallet-service reach it. When it answers one of the two, read its `problems`, see [../limitations.md](../limitations.md#wallet-service), and report the request id: only that `requestId` is refused.
2. A customer who gets 503 `OLD_TOP_UP_NOT_CONFIRMED` or `REGISTERED_ACCOUNT_NOT_CONFIRMED` sends the same request again. The second says that banking-service did not answer `GET /banking/account/{membershipId}`. Nothing was charged.
3. A top-up of wallet-service that stays `LedgerRefused` with `TOP_UP_OPENED_ELSEWHERE` has a `requestId` the ledger keeps for another owner, which the check before the charge did not see. Read `SELECT state FROM outlast_saga WHERE kind = 'top-up' AND id = $1` in the database `wallet` and the `requestId` in `GET /ledger/request-ids/{requestId}`, check what the bank holds under `recharge-<requestId>`, and see [A charge moved and the ledger keeps the top-up for nobody](#a-charge-moved-and-the-ledger-keeps-the-top-up-for-nobody).
4. Before you put wallet-service back to 0.22.0, read `SELECT retirement_id, certified_at FROM old_top_up_copy` in the database `wallet`. 0.22.0 starts top-ups when `certified_at` is set, see [the states](../flow-states.md#retiring-the-old-top-ups). When it is empty, 0.22.0 answers every new top-up 503 `OLD_TOP_UP_NOT_CONFIRMED`, as it did before the upgrade. Do not set it by hand.

## A top-up waits for a person

`WalletTopUpWaitsForAPerson`. A top-up of wallet-service ended as `ReviewNeeded`: the ledger holds its amount in `RECHARGE_SUSPENSE`, and either the bank refused the charge although the money moved, or the refund of a charge is not known or was refused. The states are in [../flow-states.md](../flow-states.md#review-of-a-top-up-of-wallet-service).

1. Open the Reviews page of the admin console. Top-ups lists them, the oldest first, with why each waits and what the bank said about its refund. Press Look into it to read what the ledger, money-service and the bank hold now and what was done before. The page of one top-up is `/reviews?topUp=<requestId>`.
2. The page offers only what the answers of the bank allow, the `refundSafety` of the top-up:
   - The bank has not said how the refund ended, `UNKNOWN`: ask the bank again, and resolve nothing until the bank says for good what became of the refund.
   - The bank finished the refund, `ROLLBACK_COMPLETED`: ask again or resolve as refunded.
   - The bank refused the refund for good, `TERMINAL_NO_REFUND`, or no refund was asked for, `NEVER_REQUESTED`: resolve as charged, which the page offers when the bank confirms that the charge moved the amount of the top-up, or as refunded with the evidence that the money went back to the customer. Without a refund asked for, the bank can also be asked to refund it.
   - The bank said both, `CONFLICT`: nothing is offered, see [the section below](#the-answers-of-the-bank-about-a-refund-conflict).
3. Give a reason code, a reason and, to resolve, the reference of the evidence. When the page says that the action waits for an approval, the amount needs a second person: another operator decides it under Top-ups on the Approvals page, see [approval-by-amount.md](approval-by-amount.md).
4. A refused action says why nothing changed, see [../errors.md](../errors.md), and the page reads the top-up again. After `NOT_CONFIRMED` or `REFUND_NOT_RELEASED` press the same action again once the service answers: what the bank said is kept.
5. A top-up the ledger refused, `LEDGER_REFUSED`, is settled by no action. Read the step and the error in the list, compare what the sides hold, and report the request id. `WalletTopUpRefusedByTheLedger` fires when one was added in the last hour.

## An action on a review was not finished

`WalletTopUpReviewActionNotFinished`. An action began, its instance stopped or lost the answer of the bank or the ledger, and its lease of 5 minutes is over. The top-up takes no other action until this one is finished.

1. Look into the top-up on the Reviews page, which names the action, who began it and until when its lease holds. The same is in `SELECT request_id, action, staff, started_at, leased_until FROM top_up_review_pending` in the database `wallet`.
2. Press the same action again, the only one the page offers. It takes the row with a new lease and finishes what the first began: a credit or a release the ledger already carried out is answered as carried out and is not posted twice, and the instance that began the action changes nothing when it comes back.
3. Another action answers 409 `REVIEW_ACTION_NOT_FINISHED`. Do not delete the row: it is what keeps a second action from the money of the first.
4. A resolution that came from an approval is sent again by the worker `approvals` by itself, every 30 seconds.

## A charge moved and the ledger keeps the top-up for nobody

`WalletTopUpMovedWithoutAnOwner`. A top-up of wallet-service ended as `LedgerRefused`, the bank moved money under `recharge-<requestId>`, the ledger does not keep the top-up for wallet-service, and money-service did not start it with the amount that moved or ended it as failed. This could happen when both services took top-ups, or when a different balance change took the request id between the old wallet preflight and its ledger credit. The money is in the account of the company, in no wallet and not in `RECHARGE_SUSPENSE`. No endpoint settles it, decision [0169](../decisions/archive/0.20.0/0169-a-review-of-a-top-up-is-settled-by-what-the-bank-said-and-money-service-finishes-the-reviews-it-holds.md), so a person does:

1. Find the top-ups in the database `wallet`: `SELECT request_id, moved_amount, checked_at, failure, failed_at FROM top_up_owner_check WHERE verdict = 'BY_NOBODY'`. `checked_at` is when the three services last answered about the top-up, and a `failure` says why the round after it learned nothing new. The log line "The bank moved the money of a top-up that the ledger does not keep for wallet-service" of wallet-service names the same top-ups each round. Read each on `/reviews?topUp=<requestId>` of the admin console, which says that the bank moved the money and no wallet has it and shows what the ledger, money-service and the bank hold.
2. Read what money-service keeps of the same `requestId`, in the database `money`: `SELECT status, membership_id, amount, review_error FROM wallet_change WHERE request_id = '<requestId>'`, `SELECT * FROM ledger_top_up_opened WHERE request_id = '<requestId>'` for its owner, and `SELECT entry_key, account_type, account_owner, amount FROM ledger_line WHERE entry_key IN ('<requestId>', 'held:<requestId>', 'released:<requestId>', '<requestId>-held', '<requestId>-released')` for its entries on the ledger. A claim in `PENDING` identifies the request but proves neither a credit nor a suspense posting.
3. Read what banking-service holds, in the database `banking`: `SELECT request_id, status, amount, failure_reason, inquired_at, inquiry_answer FROM bank_transfer WHERE request_id IN ('recharge-<requestId>', 'recharge-<requestId>-refund')`.
4. Change nothing in a database. Record the three answers with the incident and keep member and account evidence in the restricted incident record. Reconcile the original movement, any refund and the ledger postings before deciding a disposition. The money stays in the company account until then.
5. The alert stays until the bank answers that the charge did not move or the top-up has an owner: one instance of wallet-service asks again about each of these top-ups every 5 minutes, and the count does not fall while the ledger, banking-service or money-service do not answer. A top-up that both services took with the same amount is not counted: money-service credited it before its old top-ups were retired.
6. `WalletTopUpsNotCheckedForAnOwner` names the top-ups whose owner is not settled and about which the last round got no answer: `SELECT request_id, verdict, moved_amount, checked_at, failure, failed_at FROM top_up_owner_check WHERE failure IS NOT NULL AND verdict IN ('NOT_KNOWN', 'NO_TRANSFER', 'RUN_BY_MONEY_SERVICE', 'BY_NOBODY')`. Check that the service the `failure` names answers wallet-service. Do not change a row: the next round writes it again, and a row whose verdict is settled is never asked about again.

For a historical inventory, compare the stored bank records against both services and the ledger at a fixed cutoff, and compare those services back to the same bank records. Include previous refunds and statement corrections. Review every page and report any gaps in the available history. An empty alert or list does not show that historical funds were reconciled. Use preserved records for this inventory since a live bank inquiry can advance a pending transfer.

## The check of the top-ups against the ledger

`WalletTopUpsDifferFromTheLedger`, `WalletTopUpsNotCheckedAgainstTheLedger` and `WalletTopUpRunsTooLong`. A pass reads the top-ups that can still change, in `top_up_ledger_to_compare`, and those under an open finding, asks the ledger what it keeps of each, reads the top-up again and judges it only when it did not move in between. Before that it walks the entries the journal got since the pass before, for entries of top-ups that wallet-service has no top-up for, and asks the ledger again about every such entry it found earlier. It reads no top-up that agreed and can move no more, and no old entry, see [the limits](../limitations.md#wallet-service). It stops nothing and mends nothing. The states are in [../flow-states.md](../flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger). Read it on the Top-up ledger check page of the admin console, which shows the passes and the findings, or through the gateway:

- `GET /wallet/ledger-findings` lists the findings the alert counts, with `state=accepted`, `not-compared` or `all` the others, see [the contract](../api-contract.md#get-walletledger-findings).
- `GET /wallet/ledger-passes` lists the passes, the newest first.
- The sagas that have not ended are read in the database `wallet`:

```sql
SELECT id, state -> 'stage' AS stage, started_at, updated_at
FROM outlast_saga WHERE kind = 'top-up' AND ended_at IS NULL ORDER BY started_at LIMIT 50;
```

1. `WalletTopUpsDifferFromTheLedger`: read `GET /wallet/ledger-findings`. `walletService` and `ledger` hold what each side showed when the pass looked. A finding with a `lastAction` `ACCEPT` was accepted before and shows something else now: compare it with the values in `lastAction`. Compare the top-up, on the Reviews page when it waits for a person, with its entries in the journal of money-service, and report the request id. A finding is cleared only by a later pass that judges the same top-up and no longer finds it, so the alert stays until what differs is mended and the next pass has ended, up to an hour later, or until the finding is [accepted](#accept-a-finding-nothing-can-mend).
2. `MISSING`: the ledger keeps less than the step of the top-up needs. `UNEXPECTED`: it keeps more. `MISMATCH`: the member, the amount, a line of an entry or the kind of a hold differs. `LEDGER_RECORDS_DISAGREE`: the records the ledger keeps of the top-up contradict each other. `WALLET_RECORDS_DISAGREE`: the top-up cannot be read here, such as a history without its saga, and `walletService` says why. `ENTRY_WITHOUT_A_TOP_UP`: the journal holds an entry of a top-up that wallet-service opened and has no top-up of its own for, a copied one included. `ledger` lists every entry the ledger told under that id the last time a pass asked, cut at 4,000 characters, and what a page of the walk saw when no pass has asked yet. Its `requestId` is what the entry names, which can be empty or the key of an entry.
3. An `UNEXPECTED` of a top-up the ledger refused, whose `walletService` says that an earlier send may have been kept: the ledger may have taken the step once and refused the repeat. Do not conclude that somebody posted an entry past wallet-service. Compare the time of the record on the ledger with the history of the saga first.
4. `NOT_COMPARED` is no difference and is not counted by the alert. `walletService` says whether the top-up moved at both looks of the pass or the ledger did not answer for this top-up alone. With the second and `passesSeen` of 2 or more, read the records of that top-up on the ledger.
5. `WalletTopUpsNotCheckedAgainstTheLedger`: read `GET /wallet/ledger-passes`. A pass whose `result` is `INCOMPLETE` names what it could not show by the field that is set: `walked` false, the walk over the new entries did not reach its end or another instance moved the place first, `entriesNotAsked` above 0, entries without a top-up the ledger did not answer about, `notCompared` above 0, top-ups it could not judge, `ledgerWentBack`, the ledger answered from an earlier state than before, refused the walk with `LEDGER_WENT_BACK` or is another incarnation, `movedByAnotherBuild`, an instance of 0.22.0 moved the pass during a rollout. After `ledgerWentBack` the pass gave its place up: the row of `top_up_ledger_place` has no `walk_from`, the next pass starts at the end the ledger tells then, and what the ledger holds before that end is read by no walk. A ledger that was restored on purpose needs [a new incarnation](payout-control-incarnation.md), and every pass ends `INCOMPLETE` while the ledger refuses the walk. An open pass whose `asksFailed` is 8 and whose `movedAt` does not move waits for a ledger that does not answer, and the `WARN` of the worker `check-top-ups-against-the-ledger` holds `why`. An empty list means that no pass ever started: read the log of the worker.
6. `PASS` means that the pass looked at each entry the journal got since the pass before, each listed top-up and each open finding, and that the two sides agreed at the moment it looked at each. It is not a statement about now, and from 0.23.0 not one about a top-up that left the list or an entry from before the place. The count `refused` holds top-ups that ended because the ledger refused a step and that the ledger does not contradict, which is not a confirmed match: after a refused hold for a refund that was not confirmed, the ledger may keep the hold or not.
7. `WalletTopUpRunsTooLong`: read the sagas with the query above. A saga waits without a limit for a step on the ledger, so start with [a step waits](#a-step-waits-outboxmessagewaits) and [a step on the ledger whose answer was lost](#a-step-on-the-ledger-whose-answer-was-lost).
8. After the database of the ledger was restored, do not rely on a `PASS` at all for the top-ups from before the restore: a pass reads again only the listed top-ups and the open findings, and reports a record the restore lost as `MISSING` only for those. Compare the others by hand until the slow walk over the old entries exists ([#899](https://github.com/chrysaor/jaypay-rs/issues/899)). The pass notices a restore when the watermark of the ledger goes back, when the walk is refused with `LEDGER_WENT_BACK` or when the incarnation is another.
9. After an action on a review was refused, a release the ledger kept from an earlier send is found one pass later.

### Accept a finding nothing can mend

An operator accepts a finding whose cause is known and that stays as it is, such as one of a top-up the ledger refused. It mends nothing and settles no money. It says that a person looked at exactly these two values, and it takes the finding out of the alert until a pass sees another value.

1. Do not accept a finding whose cause is not known, one with money that still has to be moved or booked, or one that the next pass may clear. After a restore of a database, find out what was lost instead of accepting what the pass finds.
2. Keep the evidence where others find it, such as the issue with the entries of the journal and the history of the saga.
3. On the page, read both sides of the finding, give the reason and the evidence and press Accept, which sends the two values as the page shows them. Without the page, send `POST /wallet/ledger-findings/<findingId>/accept` with `reasonCode`, `reason`, `reference`, where the evidence is, and `walletService` and `ledger` exactly as the list showed them. 409 `FINDING_CHANGED` means that a pass saw another value meanwhile: read the finding again and judge it anew. The page reads it again itself and empties the reason, and accepts the new values only after a new reason and a new press. After a lost answer or a 503 the page sends nothing again: read the state and the history of the finding first. A repeat after a lost answer gets 409 `FINDING_ALREADY_ACCEPTED`, and `lastAction` names who accepted it.
4. 409 `FINDING_NOT_ACCEPTABLE` for an `ENTRY_WITHOUT_A_TOP_UP` means that no step has asked the ledger for all the entries under its id yet. Wait for the pass to leave `WALKING`, or for the next pass when this one has `entriesNotAsked` above 0, read the finding again and send what it shows then.
5. 409 `FINDING_EVIDENCE_CUT` cannot be accepted: what the finding shows is cut, and a change behind the cut would not be seen.
6. An acceptance made by mistake is taken back with Withdraw on the page or `POST /wallet/ledger-findings/<findingId>/withdraw`, and the alert counts the finding again within a minute. `GET /wallet/ledger-findings/<findingId>/actions` keeps both.

An accepted `ENTRY_WITHOUT_A_TOP_UP` stays accepted while a pass walks and after a pass that could not ask the ledger about it, because the finding shows the entries the ledger told the last step that asked. It counts again in the minute after a step whose answer held an entry more or an entry less, and `lastAction` then holds the entries that were accepted beside the ones the finding shows.

## The answers of the bank about a refund conflict

`WalletTopUpRefundEvidenceConflicts`. A top-up in review about whose refund the bank said both that it finished and that it was refused answers 409 `REFUND_EVIDENCE_CONFLICTS` to every action, and the Reviews page shows it without an action. No endpoint settles it, and none forces it, decision [0169](../decisions/archive/0.20.0/0169-a-review-of-a-top-up-is-settled-by-what-the-bank-said-and-money-service-finishes-the-reviews-it-holds.md). Treat it as an incident:

1. Change nothing. The code only ever adds to `top_up_review_action`, and the rows are the evidence.
2. Read what was kept, in the database `wallet`: `SELECT action_id, action, outcome, observed, staff, reference, acted_at FROM top_up_review_action WHERE request_id = '<requestId>' ORDER BY action_id`, and in the database `money`: `SELECT status, amount FROM wallet_change WHERE request_id = '<requestId>'`.
3. Read what banking-service holds, in the database `banking`: `SELECT request_id, status, amount, failure_reason, inquired_at, inquiry_answer FROM bank_transfer WHERE request_id IN ('recharge-<requestId>', 'recharge-<requestId>-refund')`.
4. Ask the bank outside JayPay what it did with the two ids, and compare with the statement of the day, see [Statement of the bank](../flow-states.md#statement-of-the-bank).
5. Open an issue with the rows and the answer of the bank. The amount stays in `RECHARGE_SUSPENSE` and the balance of the member is unchanged until the issue is decided.

## Retiring the old top-ups

A person retires the old top-ups of money-service once, with 0.21.0, and wallet-service 0.21.0 certifies its copy against that retirement: steps 1 to 8 of [Retiring the old top-ups](https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/wallet-top-ups.md#retiring-the-old-top-ups) at the tag `v0.21.0`. See decision [0170](../decisions/archive/0.20.0/0170-money-service-retires-its-old-top-ups-once-under-a-record-and-wallet-service-certifies-its-copy-against-it.md) and [flow-states.md](../flow-states.md#retiring-the-old-top-ups). money-service does not start before it, see [Before the upgrade to 0.22.0](#before-the-upgrade-to-0220). Only 0.21.0 has the routes, the reviews and the script the steps use.

After the retirement, do not roll money-service, wallet-service or money-query-service back to a release before 0.20.0: such a release does not read the retirement and may start legacy work again. Nothing in this release looks for work of an old top-up that such a release or a restored database brings back, so check a restored database `money` with the query below before money-service starts on it.

The retirement does not reconcile every past record of money-query-service. It covers the notices set aside and sent again one by one, the notices sent in the usual way by the reader having passed the offsets of step 3, and the recharges still waiting or parked from before the admission closed. A difference found later in the totals of money-query-service is a separate issue.

## Before the upgrade to 0.22.0

An environment goes to this release only from 0.22.0, which starts only on a database whose old top-ups are retired, decision [0233](../decisions/archive/0.22.0/0233-a-new-database-starts-with-the-old-top-ups-retired-and-money-service-does-not-start-on-one-that-is-not.md). From an older release, take the steps of [the page of 0.22.0](https://github.com/chrysaor/jaypay-rs/blob/v0.22.0/docs/runbooks/wallet-top-ups.md#before-the-upgrade-to-0220) first. This query, which only reads, says what the database `money` holds of old top-ups:

```sql
SELECT (SELECT count(*) FROM top_up_retirement) AS retired, (SELECT closed_at FROM top_up_admission) AS closed_at, (SELECT count(*) FROM wallet_change change WHERE change.change_type = 'INCREASE' AND change.refunded_request_id IS NULL AND (change.request_id NOT LIKE 'remittance-%' OR change.status NOT IN ('SUCCEEDED', 'FAILED', 'VOIDED') OR change.request_id IN (SELECT line.account_owner FROM ledger_line line WHERE line.account_type = 'RECHARGE_SUSPENSE' GROUP BY line.account_owner HAVING sum(line.amount) <> 0)) AND NOT EXISTS (SELECT 1 FROM ledger_top_up_opened opened WHERE opened.request_id = change.request_id)) AS old_top_ups, (SELECT count(*) FROM outlast_saga WHERE kind = 'recharge') AS sagas, (SELECT count(*) FROM outlast_outbox WHERE kind IN ('check-membership', 'check-registered-bank-account', 'request-firm-banking', 'inquire-firm-banking', 'rollback-firm-banking', 'wallet-recharged')) AS messages, (SELECT count(*) FROM outlast_deadline WHERE kind = 'durably-saga:recharge') AS deadlines, (SELECT count(*) FROM approval_request WHERE action = 'RESOLVE_RECHARGE_REVIEW') AS approvals, (SELECT count(*) FROM wallet_recharged_set_aside) AS set_aside;
```

1. `retired` is 1: nothing is to do. `sagas` also counts the ones that ended. After a restore, `messages` or `deadlines` above 0 is work of an old top-up that nothing in this release runs: open an issue.
2. money-service ended with `OLD_TOP_UPS_NOT_RETIRED`: `top_up_retirement` has no row, so 0.22.0 never started on this database, and an old top-up that still runs would be ended by no code of this release. Nothing was changed, and no setting turns the check off. Put the services back to 0.21.0, take the steps of the page of 0.22.0, upgrade to 0.22.0 and then to this release. wallet-service 0.21.0 certifies its copy on the schema of this release, but a comparison that finds a difference fails there, because `handover_difference` is dropped: read the difference in the log and the two databases.
3. A local stack or a kind cluster whose volumes hold top-ups from a build before the handover ends the same way. `make seed` makes the databases again, or run the stack at the tag `v0.21.0` to keep their data.

## Going back

0.22.0 is the oldest release to go back to.

1. Put wallet-service and money-service back together. wallet-service 0.22.0 beside this money-service starts and finishes top-ups, but reads `GET /money/old-top-ups` for the owner of a refused top-up and for the page of a review, which this release answers 404: the top-up stays as not checked, and `WalletTopUpsNotCheckedForAnOwner` can fire.
2. Check `old_top_up_copy` before wallet-service goes back, step 4 of [the retirement](#the-retirement-of-the-old-top-ups-that-wallet-service-keeps).
3. money-service 0.22.0 runs on the schema of this release. It reads the retirement, the admission and the notices set aside at its start, and their tables are unchanged.
4. wallet-service 0.22.0 charges the bank without a claim and cannot read the failure reason of a claim that was refused. Once a top-up was claimed, going back needs the conditions of [Switch to the ledger claim](#switch-to-the-ledger-claim).
5. The environment has neither `WALLET_TOP_UPS_OPEN` nor `LEDGER_TOP_UPS_OPEN` any more. 0.22.0 reads neither.
6. The pass of wallet-service 0.22.0 over its top-ups runs on the schema of this release and reads every top-up and the whole journal again, as it did. It leaves `top_up_ledger_to_compare` and `top_up_ledger_place` as they are and lists no top-up it begins. While both releases run, a pass one of them moved and the other takes ends `INCOMPLETE`, so `WalletTopUpsNotCheckedAgainstTheLedger` can fire during a long rollout. After coming forward again, the top-ups 0.22.0 began are compared only when the walk sees an entry of them, see [the limits](../limitations.md#wallet-service).
