# Known limitations

JayPay is not safe to run with real money or real users: the bank is a fake inside banking-service, and no bank or card network is connected. The limits below are those of the services that the stack runs.

**Customers**

- A top-up through the customer site withdraws from the linked bank account, and that bank is a fake inside banking-service that accepts every transfer except one from or to an account number that ends in `-refused`.
- A sign-up finds a member of the same email address that waits for its account by opening the email of every `PENDING` member, because the email is sealed with a fresh nonce and no column can be compared. A sign-up that comes after another one went on with that member goes on again with its own values.
- The gateway admits a customer token without a member id, and only the services refuse it. The sign-in pages count their own 300 requests a minute per address, apart from the API ([chrysaor/JayPay#255](https://github.com/chrysaor/JayPay/issues/255)).
- On Compose a service port that is reached directly, not through the gateway, trusts the request without a token. On Kubernetes a service takes a call only with a token that proves the name of the caller, see [Service identity](../SECURITY.md#service-identity).

**Services trust the machine and the network**

- wallet-service signs in as the user `wallet`, which may not read the sessions of another role, so its `db_oldest_transaction_seconds` leaves out a transaction that a person or another role keeps open on the database `wallet`. Granting it `pg_read_all_stats` would show it the statements of every database, which the user of its own is there to stop ([#579](https://github.com/chrysaor/jaypay-rs/issues/579)).
- Compose publishes no service port on the host, so a request without the customer site mark reaches a service only from a container in the Compose network. On Compose a service takes the name a caller declares and checks no proof of it.
- Health and metrics answer only on the management port 9080, which no host port publishes, but any container in the Compose network reaches it.
- On the local cluster a pod of an image of this repository without provenance runs with a warning, and in no cluster is an image of another registry checked for a signature, see [Image provenance](../deploy/README.md#image-provenance).

**Staff sign-in**

- Keycloak offers an authenticator app to every staff account but does not require one.
- Disabling a staff account in Keycloak stops its next sign-in at once, but an access token it already holds keeps working for up to 3 minutes.
- The local stack runs Keycloak over plain HTTP.

**Bank and settlement**

- A remittance to a bank account whose transfer the bank did not answer cannot be refunded by hand until the bank answers a repeat: banking-service cannot say that the transfer never reaches the bank, and no person can end it ([#256](https://github.com/chrysaor/jaypay-rs/issues/256)).
- A merchant record that was stored with a fee rate of 10000 basis points before the limit of 1000 keeps it. A payment of such a merchant has a payout of 0, which the ledger does not record, so it stays `PAID` and no list shows it. Set the rate of the merchant to 1000 or less: payments taken after that settle, the ones taken before keep the rate they were taken at.
- The reports of the settlement site read copies that ClickHouse makes of the whole of `payment`, `payout`, `ledger_entry` and `ledger_line` every minute, and nothing copies only what changed. That fits tables of thousands of rows. It stops fitting when a copy takes a large part of the minute or a table nears ten million rows: `SettlementCopySlow` fires once a copy has taken more than 20 seconds for 5 minutes, and the change to make then is change data capture over logical replication, see decision 0088. The number of rows itself is not measured.

**Background tasks**

- Three background tasks still end for good when they panic, and only a restart of the process starts them again. Their panics are not counted in `jaypay_worker_panics_total` ([#277](https://github.com/chrysaor/jaypay-rs/issues/277)):
  - The sender of flow steps in `libs/common/src/flow.rs` owns the queue that the services put steps into, so a new start of it would have no queue. After such a panic `flow_steps_dropped_total` counts every later step as dropped with the reason `sender_stopped`, and `FlowStepsDropped` fires.
  - The task of a Kafka consumer in `libs/common/src/consumer.rs` that connects and starts a reader for each partition. A reader that panics is started again by that task already, which itself only connects and lists the partitions.
  - The run of traffic-generator, a load tool that no environment depends on.

**Local dependencies**

- Vault runs in dev mode: it keeps the key in memory, unsealed, and writes it again from `ENCRYPTION_KEY` at every start, and its root token sits in `infra/docker/.env`.
- Grafana lets anyone on the machine view dashboards and query ClickHouse and Prometheus through them without a login.
- Kafka takes any client on its loopback port without credentials.

[SECURITY.md](../SECURITY.md) explains how to report a vulnerability and lists the CodeQL, Trivy, gitleaks and Dependabot checks and when each one runs. [chrysaor/JayPay#53](https://github.com/chrysaor/JayPay/issues/53) tracks the endpoints and fixes that the two sites still need.

## By service

### membership-service

- `PUT /memberships/{membershipId}` edits the member named by `membershipId` in the request body and ignores the id in the path.
- When the sweep finds no account while Keycloak still works on a request for it that started more than 5 minutes before, the sign-up is undone and that account stays without a member once Keycloak finishes it. Two replicas may check the same member at once, and both record their check.
- When a lookup finds no account while Keycloak still works on the request that timed out, that account stays without a member once Keycloak finishes it.
- When the account of an edit was changed and the member then cannot be stored, the two differ until the same edit is sent again.
- A search of `GET /memberships` by name reads the whole table, because no index covers a part of the name.

### banking-service

- The fake bank accepts every account and every transfer to an account number that ends in neither `-refused` nor `-processing`. It shares the database of banking-service, so a transfer the database lost is one the fake bank never received.
- A transfer left `PENDING` stays that way until the same request is sent again or an inquiry settles it. Nothing retries it or asks about it in the background.
- A send that is refused is stored as not moved, because only an inquiry tells whether the money moved. No list and no action of the admin console shows a `REFUSED_BUT_MOVED` transfer yet, only the alert.
- A transfer whose request stopped while it held the lease cannot be asked again for up to 60 seconds, the price of a lease that outlasts the 30 seconds the bank gets. Until then the same request answers `TRANSFER_NOT_CONFIRMED`, a charge `2` and a rollback `UNCONFIRMED`, after waiting up to 5 seconds.
- A caller that left after its 10 seconds learns the answer of the bank only from the same request sent again. While the first request still waits for the bank, that repeat answers `TRANSFER_NOT_CONFIRMED`, `2` or `UNCONFIRMED` after up to 5 seconds, so a bank that takes 30 seconds is asked about several times before the answer is known.
- A request whose caller left is not waited for when banking-service shuts down. It ends as a process that stopped does, with a `PENDING` row and a lease.
- The bank is asked a second time under the same id when a request stops after the bank answered and before the answer is committed, or when a process stalls for longer than the 30 seconds between the wait for the bank and the end of the lease. Only the bank's deduplication by request id keeps the money from moving twice then.
- `asks` counts a request that took the lease and stopped before it reached the bank as an ask, so a `PENDING` row with `asks` above 0 says that the bank may have been asked, not that it was.

### wallet-service

- A deadline of a top-up that used all its attempts, and a top-up that ended waiting for a person, have no action of a person yet: no page lists them and nothing runs such a deadline again. `DeadlineFailed` says how many deadlines gave up, and [runbooks/wallet-top-ups.md](runbooks/wallet-top-ups.md) says how to read them.
- A fact of `jaypay.ledger.entries` names its top-up only by the `requestId` in its entry, so a credit another flow posted under the same `requestId`, with the same member and amount, would move a top-up of wallet-service that waits for its credit. The ledger refuses a top-up step of wallet-service for a `requestId` another flow opened. Nothing yet compares the ids of the facts it took with the ids the ledger published, [#453](https://github.com/chrysaor/jaypay-rs/issues/453).
- The top-ups money-service started and has not ended, such as the ones in review, stay in money-service: its workers finish them and its reviews settle them, and nothing moves them to wallet-service, decision [0169](decisions/0169-a-review-of-a-top-up-is-settled-by-what-the-bank-said-and-money-service-finishes-the-reviews-it-holds.md). The comparison of the handover compares top-ups, with their credits and holds. Nothing compares the balances, the journal and the open items around the handover.
- The copy of the top-ups money-service started is not finished while money-service starts top-ups or has anything of one left that the `drain` of [`GET /money/old-top-ups`](api-contract.md#get-moneyold-top-ups) counts, so it stays open until staff settled the last review of money-service. It does not finish either while money-service runs a release that sends no `drain` or one of another version. A top-up of an earlier release that is `PENDING` or held with no saga running and no review, or settled with money left in its suspense, keeps it open too, and no action of the admin console settles it, see [runbooks/wallet-top-ups.md](runbooks/wallet-top-ups.md#the-handover). A finished copy is read again every 25 minutes, so work money-service has of an old top-up again, such as a notice set aside and sent again, opens it again up to 25 minutes late. Until then the first page of every list of the top-ups of a member, and every list without a page, reads all the top-ups money-service started for that member, 500 a request, before it answers. While money-service does not answer, the list answers the top-ups wallet-service holds, the copied ones as old as the last read, and misses a top-up money-service started that was never copied. Nothing in the answer says so.
- A top-up money-service left as `ROLLBACK_UNCONFIRMED` or `CHARGE_REFUSED_BUT_MOVED` with its saga ended and without a review is settled by nothing in money-service and stays listed with that status. The code of money-service leaves none, and [runbooks/wallet-top-ups.md](runbooks/wallet-top-ups.md#the-handover) says how to find one.
- [`GET /ledger/request-ids/{requestId}`](api-contract.md#get-ledgerrequest-idsrequestid) answers `UNKNOWN` with `KIND_NOT_PROVABLE`, and `GET /ledger/legacy-top-ups` lists, every recharge that failed for want of a registered bank account before this release: it kept no command, no saga and no entry, so nothing tells it from a direct credit that failed. No money moved for any of them. Nothing settles or classifies them yet, so while one is listed wallet-service does not certify its copy against the retirement of the old top-ups, see [flow-states.md](flow-states.md#retiring-the-old-top-ups), and the removal of the saga waits until a later part of #572 settles them.
- A top-up under a `requestId` wallet-service does not know starts only when money-service answers `GET /money/old-top-ups`, also after the copy is finished, until the saga of money-service is removed. While it does not, the request is answered 503 `OLD_TOP_UP_NOT_CONFIRMED` and nothing changed.
- wallet-service asks money-service about a `requestId` and starts the top-up in two steps. A `requestId` that reaches money-service between the two, from a caller inside the network while `MONEY_TOP_UPS_CLOSED` is not `true`, runs in both: the bank charges it once, the ledger credits it once, and the top-up of wallet-service stays `LEDGER_REFUSED` for a person. When the two requests name another amount or another account, the bank takes the first and refuses the other with `REQUEST_ID_REUSED`: the service the bank refused fails its top-up, and when that is the one that holds the `requestId` on the ledger, the money the bank moved is credited to nobody. `WalletTopUpMovedWithoutAnOwner` fires for it and `GET /wallet/reviews/{requestId}` shows it, but no action settles it: a person does, outside JayPay, see the [runbook](runbooks/wallet-top-ups.md#a-charge-moved-and-the-ledger-keeps-the-top-up-for-nobody). A top-up the ledger refused whose owner is not settled, because the bank has no transfer of it, money-service still runs it or nobody keeps it, is asked about every 5 minutes for as long as it stays so: nothing ends the asking but a settled verdict, and a top-up the ledger refused is not counted before the first round after it ended.
- The reviews, the approvals and the comparisons of the handover of wallet-service have no page in the admin console. Staff call `/wallet/reviews`, `/wallet/approvals` and `/wallet/handover-comparisons` through the gateway.
- A top-up of wallet-service the ledger refused, `LEDGER_REFUSED`, is listed and settled by no action.
- An environment that ran a build of develop from before 0.20.0 can hold top-ups of wallet-service that money-service marked as in review. Nothing clears the mark, and the rollout waits until none is left, see the [runbook](runbooks/wallet-top-ups.md#the-handover).
- A top-up in review at money-service or at wallet-service about whose refund the bank said both finished and refused is settled by no endpoint. It stays in the list with that as `lastError` until the bank is asked outside JayPay, see the [runbook](runbooks/wallet-top-ups.md#the-answers-of-the-bank-about-a-refund-conflict).
- No endpoint settles a top-up in review on the evidence of a person alone. A top-up whose refund the bank never answers for good stays in review, decision [0169](decisions/0169-a-review-of-a-top-up-is-settled-by-what-the-bank-said-and-money-service-finishes-the-reviews-it-holds.md).
- At the moment the gateway starts sending top-ups to wallet-service, the same new `requestId` can reach an instance of money-service of the release before and wallet-service at once. Each runs its saga. Both charge the bank under the same id, which the bank takes once, and the ledger credits the `requestId` once: the step of wallet-service is refused with `TOP_UP_OPENED_ELSEWHERE`, its top-up stays `LEDGER_REFUSED` and `PENDING` in the list, and a person checks it, see [runbooks/wallet-top-ups.md](runbooks/wallet-top-ups.md#the-handover).
- A `requestId` of a top-up is at most 48 characters since the handover. money-service took 64. The customer site sends 36.
- The parked records of wallet-service are not on the Parked records page of the admin console, because the gateway routes only the top-up routes to wallet-service. An operator calls `GET /wallet/parked-records` on the service, see [runbooks/wallet-top-ups.md](runbooks/wallet-top-ups.md).

### money-service

- `POST /money/increase` adds to a wallet without a bank withdrawal. The gateway routes it for no site, so only a caller inside the network reaches it, and a service checks no caller. The customer site tops up through `POST /money/increase-eda`, which answers 403 `NOT_YOUR_MEMBERSHIP` when the signed-in member names another member.
- `GET /money/top-ups/{membershipId}` does not tell a direct top-up from a saga top-up, because a `wallet_change` row does not record which one it was. A top-up whose caller chose a request id that starts with `remittance-` is not listed.
- The bank account of the ledger is what the ledger records, not a balance read from the bank. Since [#33](https://github.com/chrysaor/jaypay-rs/issues/33) it is compared each day with the closing balance of the statement, see the comparison above, and nothing corrects it. A remittance between two members takes the amount out of the bank account with its debit and brings it back with its credit, so the bank account is low by a remittance that is not finished.
- Nothing closes the items of the direct top-up clearing. They stay open until a bank transfer is matched with them, which nothing does yet.
- The ledger tells the credit of a remittance from a direct top-up only by its request id. An increase `remittance-<id>-increase` that a caller sends with the amount of a debit `remittance-<id>-decrease` it did not make, before remittance-service credits it, is booked against the bank, not the direct top-up clearing.
- The ledger starts at the migration `V2`. The payments, fees and payouts before it are not in the ledger. A payment taken before it and not settled is refused as `PAYMENT_DEBIT_NOT_IN_LEDGER` since 0.14.0 and waits on the list of unpaid payments of payment-service, with no action that pays it out, because data from before the ledger are no longer considered, see decision [0063](decisions/archive/0051-0100/0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md). The fee of a payment taken before `V2` never enters the fee revenue.
- `GET /ledger/reconciliation/runs` is not routed through the admin gateway and answers on the service port. `GET /ledger/reconciliation` is, for a viewer, and a viewer's requests share its limits with the services that call it, see [api-contract.md](api-contract.md#get-ledgerreconciliation).
- One money-service reconciles the whole ledger each minute, and each reconciliation asked for reads it again. Reads asked for with `freshness` or a deadline start at least 5 seconds apart on each instance, not across instances, and a request of a service with neither starts one at once. A ledger that goes off shows in the gauges up to a minute and a scrape later, and the age of a clearing item is its age at the last reconciliation.
- The oldest item of the direct top-up clearing only grows older, because nothing closes those items, so its age says nothing that needs action.
- The first comparison of the bank balance after 0.20.0 reads the whole `BANK` account of the ledger again, [#569](https://github.com/chrysaor/jaypay-rs/issues/569), and so does a comparison after a row that an instance of 0.19.0 wrote while both releases run. It took 3 seconds for 1,000,000 entries in a test. The limit of 30 seconds, `BALANCE_READS_THE_LEDGER_FOR_AT_MOST`, is a constant, so a ledger about ten times larger stays `LEDGER_NOT_READ` until a release raises it.
- The sums the comparison of the bank balance keeps are verified once a day, [#679](https://github.com/chrysaor/jaypay-rs/issues/679), so wrong sums can stay a day before `BankBalanceSumsMismatch` fires. A day compared in that time on sums that were wrong keeps its outcome, and only `built_on_sums_state` of its row says that the sums were not verified. After a mismatch nothing replaces the sums until a later step of that issue: each day sums the whole `BANK` account again under the 30 seconds of the comparison, and a ledger too large for that leaves every day `LEDGER_NOT_READ`. No difference closes by a later day in that time, so a person resolves each. An instance of a release before 0.21.0 that still runs during a deployment does not know the quarantine. The verification sums the whole `BANK` account, so its read grows with the ledger: it took 2 seconds for 1,000,000 entries of two lines each on a developer machine. Its period of 24 hours and its limit of 60 seconds, `BANK_BALANCE_SUMS_ARE_VERIFIED_FOR_AT_MOST`, are constants. Every instance verifies once when it starts, one at a time, so a deployment of several instances sums the ledger that many times. No endpoint and no page lists the rows of `bank_balance_sum_verification`, and the Bank statement page does not show the `builtOnSumsState` of a day yet: an operator reads the tables or the answer of `GET /ledger/bank-balance/comparisons`.

### remittance-service

- The sender comes from the request body, not from a token, so a caller can send money from any member's wallet ([#91](https://github.com/chrysaor/JayPay/issues/91)).
- A remittance that money-service or banking-service did not confirm within its sweeps waits for an operator or a repeated request. The admin console does not show it. An operator finds it in the error log, or in the `remittance` table by a status other than `COMPLETED`, `FAILED`, `REFUNDED` or `REFUND_CLOSED` and `sweep_attempts` at five.
- A remittance closed as `REFUND_CLOSED` leaves the sender debited in the ledger. What was done for the sender, such as an entry under Adjustment in the Ledger of the admin console, which calls `POST /ledger/adjustment-requests`, is named in the reference of the action and is not checked by remittance-service.
- A process that dies between the count of a sweep and the call that sweep would have sent uses one of the five sweeps of that one remittance without a call. The count comes first so that no call goes out uncounted. A remittance whose process died there five times is listed for review with five attempts although fewer calls were sent.
- A refund by hand of a `TRANSFERRING` remittance is refused for as long as the bank says it still processes the transfer or cannot be reached. Only the answer of the bank ends such a remittance.
- A refund by hand that stops between the void and its own commit leaves a remittance that still reads `DEBITED` or `TRANSFERRING` and can only be refunded: the next try is refused by the voided id and refunds the sender. The `review_action` row with the outcome `STARTED` is what says that a person began it.
- remittance-service trusts any caller and calls money-service and banking-service without service-to-service authentication ([#100](https://github.com/chrysaor/JayPay/issues/100)).
- The limit of an amount and the timing of the sweep are constants in `backend/services/remittance-service/src/lib.rs`, so changing them takes a new image.

### payment-service

- The paying member comes from the request body, not from a token, so a caller can pay from any member's wallet ([#91](https://github.com/chrysaor/JayPay/issues/91)).
- A merchant switched off after a settlement run read the list still gets the payouts of that run. A payout the bank did not answer before the merchant was switched off is asked again only once the merchant is switched on.
- The payout account is not part of the merchant record. The settlement pays the account the merchant registered in banking-service.
- A payout the bank refuses keeps its payment `PAID` until the merchant registers another account. A refusal for a reason that passes, with the same account, is never sent again.
- An unanswered payout is sent to the account it was first sent to, even after the merchant changes the account, until the bank answers.
- The payout stop reads the reconciliation once, at the start of a run. A ledger that goes off during the run is found by the next run, and the payouts of that run are sent.
- A difference in the payables of one merchant stops every payout until a settlement manager lifts the stop, although the reconciliation names the merchants in `scope` `MERCHANT_ONLY`, until [#686](https://github.com/chrysaor/jaypay-rs/issues/686) stops only the payouts of those merchants. A run with more than 100 rows of merchants is `GLOBAL`.
- A money-service that does not answer, during a restart or a rollout, stops the payouts when a payment is due in that time.
- The gauge keeps its last value while the `payment` database does not answer, and an instance learns of a stop or a lift that another instance stored only at its next settlement run.
- A payment that money-service did not confirm within its sweeps waits for an operator or a repeated request. The admin console does not show it. An operator finds it in the error log, or in the `payment` table by the status `REQUESTED` and `sweep_attempts` at five.
- A repeated request that reads a payment in review just before a staff member starts to close it still sends its debit, because the debit is a call to money-service and payment-service holds no lock across it. money-service applies the debit or the void, whichever comes first. When the debit comes first and the close does not get the answer of the void, the payment ends `PAID` with a close that did not finish, the payment leaves the Reviews list and payment-service logs an error with the payment id ([#656](https://github.com/chrysaor/jaypay-rs/issues/656)). A close that finishes later than a retry by another staff member makes the close the last action again, and the next retry lifts it, until the decision reads `close_requested_at`, which only the start of a close sets ([#666](https://github.com/chrysaor/jaypay-rs/issues/666)).
- A process that dies between the count of a sweep and the debit call that sweep would have sent uses one of the five sweeps of that one payment without a call. The count comes first so that no call goes out uncounted. A payment whose process died there five times is listed for review with five attempts although fewer calls were sent.
- payment-service itself does not check who creates, lists or revokes a key beyond the mark of the customer site, as it does not check who changes a merchant. The gateway does: the signed-in merchant on the customer site, and on the admin console every staff role for the list and an operator for the revocation. The admin console routes no creation of a key, so a key goes out only to the merchant.
- The gateway routes only the two endpoints of the checkout sessions for an API key. The reads of a merchant, the refunds and the webhook endpoints answer a key at the service, and no route of the gateway carries a key to them yet.
- `GET /payment/checkout/{sessionId}` does not say whether the merchant is switched off, so the checkout screen learns it only when the member pays.
- A member whose balance is below the amount of a session cannot try the same session again. The merchant opens another one under another `orderId`, so one order of the shop can have two order ids at JayPay.
- A payment of `POST /payment/request` carries no order id, and the request takes none. The answers with a payment of `POST /payment/request`, `GET /payment/history/{membershipId}` and `GET /payment/normal-status` carry no `orderId`, so the member who paid does not see it. The consoles of staff do not show or search the order id, and no endpoint answers one payment by its order id other than the filter of `GET /merchants/{merchantId}/payments`.
- A session whose payment money-service never confirmed stays `OPEN` after its 15 minutes, with a `paymentId`, until the same member approves it again or an operator finishes the payment.
- A member who holds the id of a session can end it as `FAILED` by sending `POST /payment/request` with that id for another merchant or amount. It costs that member the payment and pays the session nothing.
- Nothing calls the merchant when a session is paid. The merchant reads the session, and the webhook of a payment is [#341](https://github.com/chrysaor/jaypay-rs/issues/341).
- The rows of `merchant_api_key` and `checkout_session` are never deleted.
- A merchant can receive a webhook event more than once, and the events of one merchant can arrive out of order while an earlier one waits for a retry. An endpoint that keeps failing stays `ENABLED`, and nothing disables it on its own. A new `PAYMENT_WEBHOOK_ENCRYPTION_KEY` cannot open the signing secrets sealed with the old one, so every endpoint then needs a rotation. The rows of the webhook tables and of `outlast_outbox` are never deleted. The console of staff does not show the endpoints, the deliveries or the statement yet.
- A merchant does not see since when and why it is switched off, only that it is: payment-service does not store it.
- The summary and the lists put a payment in the period of its request, not of its approval or its payout, so a payment the sweep finished after midnight counts on the day it was requested.
- The customer site routes the reads of a merchant for every signed-in member, and a member that is not a merchant reads empty lists and zeros of its own number.
- The reconciliation of each merchant holds the payouts of a merchant from the first reconciliation that sees a mismatch. A payment whose id was taken before the books were read and that commits after it can show as a mismatch for one reconciliation, and then the payouts of that merchant leave one settlement run later. It reads the whole `payment` table and every merchant of the ledger, in each settlement run and on its own schedule, in every instance. A mismatch smaller than a payment in flight hides until that payment moves on. `SALES` holds by itself while the check constraint `payment_fee_and_payout_make_the_price` holds, so only a change of the schema breaks it. A `SETTLED` payment without an attempt, such as one that `POST /payment/finish-settlement` or a payment-service before 0.8.0 settled, is a `SETTLED_PAYOUTS` mismatch, and a payout the ledger recorded with an opening entry, `opening:payment:<paymentId>`, is a `FEES` mismatch, because the fee of its payment never entered the fee revenue. The ledger is not compared with what banking-service sent ([#279](https://github.com/chrysaor/jaypay-rs/issues/279)), and no admin console screen shows the mismatches yet ([#288](https://github.com/chrysaor/jaypay-rs/issues/288)). See decision [0068](decisions/archive/0051-0100/0068-the-payments-of-each-merchant-are-reconciled-against-the-ledger-and-the-payouts.md).
- The price limit, the default fee rate, the lifetime of a checkout session and the timing of the sweep and the settlement are constants in `backend/services/payment-service/src/lib.rs`, so changing them takes a new image.
- The reports of the settlement site read whole copies that ClickHouse makes again every minute, each table at its own moment, so a report can be a minute behind PostgreSQL and a report over two copies can show a payment without the payout of the same minute. A restart of `settlement-clickhouse` empties the copies until the first refresh. The connection from ClickHouse to PostgreSQL is not encrypted. Decision [0088](decisions/archive/0051-0100/0088-the-reports-of-the-settlement-site-read-copies-that-a-clickhouse-of-their-own-makes-from-postgresql.md).

### money-query-service

- Only saga top-ups reach the read model. `POST /money/increase` writes no record, so the total can differ from the sum that money-aggregation-service returns.
- A top-up whose member has no address, or whose address membership-service did not give, is not in a total until it has one. `GET /money/query/recharges-waiting-for-address` lists them, and the answer of a total does not say that it leaves some out.
- A top-up that waited is counted at the address the member has when it is added, not the one at the time of the top-up.

### event-flow-service

- `POST /money/increase` publishes no steps.
- A request that is refused and then sent again under the same request id keeps the first, failed copy of its first step.
- A flow whose records were lost while Kafka was down shows fewer steps or stays in progress.
- A settlement waiting for a merchant account sends its first step again on every run until the account appears. The service keeps the first copy, so the flow shows when the wait began.
- A record is handled at least once. When a partition moves to another instance, or an instance stops before its last commit, the records since the last commit of at most a second before are handled again. The step table and the inbox keep it correct.
- When a new member joins the group, the readers of the partitions that move are stopped in the middle of a record, and the new owner handles that record again.
- The services still write to Kafka with the client `rskafka`, so a service that reads and writes carries two Kafka clients.
- A consumer group that has no offset committed in Kafka, and no row in `kafka_consumer_offset` that a release before left, reads the whole topic from its start. Each step it already holds stays as it was.
- The retention period is a constant in `backend/services/event-flow-service/src/lib.rs`, so changing it takes a new image.
- A record is read only in the shape the producers write: an amount that is a string or a fraction, or a time that is a number, makes it parked.
- A parked record is listed as text, so a value that is not UTF-8 shows replacement characters. The row holds the bytes.
- A database that answers some statements and fails others for about a minute can park a record that is whole. Processing it again adds it.
- The list of parked records shows the oldest 100. The count is of all.
- `GET /flows/{flowType}/{flowId}` with an encoded `/` in the id answers 404 `FLOW_NOT_FOUND`.

### frontend-web

- A customer cannot reset a forgotten password or change the email address of the account, and the email address is not verified.
- The chart of the merchant console draws one bar for each bucket that holds payments, so a day without payments has no bar, and its table has no row for it.
- `/history` does not show what a merchant received or what settlement paid out, and does not tell a direct top-up from a saga top-up. A member who is no longer valid is named `member <id>`.
