# Alerts

Prometheus evaluates the rules in [`infra/docker/prometheus/alerts.yml`](../infra/docker/prometheus/alerts.yml), and `promtool` tests each of them in [`alerts.test.yml`](../infra/docker/prometheus/alerts.test.yml) as part of `make verify STEPS=charts`. Prometheus sends every firing alert to Alertmanager, which delivers it to Slack and Discord. The decision behind the delivery and the severities is [0081](decisions/0081-alerts-reach-slack-and-discord-through-alertmanager-by-severity.md).

## Severity

Every alert carries the label `severity`.

| Severity | Meaning | Delivery |
| --- | --- | --- |
| `critical` | Money moved wrongly, may move wrongly, or stopped moving for everyone. A person acts now. | Sent after 10 seconds, repeated every hour while it fires, with `@here` |
| `warning` | Work waits for a person or a part of the stack is impaired. A person acts within the working day. | Sent after 30 seconds, repeated every 12 hours while it fires |

An alert without `severity` is delivered as a warning, so a rule that forgets the label is still seen. Alertmanager groups the alerts of one alert name, environment (`namespace`) and service into one message, sends a group that changes at most every 5 minutes, and sends a message when the group is resolved.

## Inhibition

Alertmanager holds an alert back while another alert explains it.

| While this fires | It holds back | Of the same |
| --- | --- | --- |
| `ServiceDown` | every other alert | environment and service |
| `SettlementPayoutsStopped` | `PaidPaymentNotPaidOut` | environment |
| `FlowsNotFinishing` | `FlowRefusalRateAboveUsual`, `FlowFailureRateHigh` | environment, service and flow |

## Delivery

The webhook addresses are secrets. They come from `ALERT_SLACK_WEBHOOK_URL` and `ALERT_DISCORD_WEBHOOK_URL` only: in `infra/docker/.env` for Compose and in the Secret `jaypay` for Kubernetes, where both keys are optional. The repository holds neither a value nor a default. At start, `infra/docker/alertmanager/start.sh` writes each address that is set into a file under `/tmp/alertmanager` that only the Alertmanager user reads, and leaves the channel of an address that is not set out of the configuration. With no address the stack starts, Alertmanager keeps and shows the alerts at http://localhost:9093 and in Grafana, and sends nothing.

A message names the alert, its service and environment, whether it fires or is resolved, its summary with the ids or counts an operator needs, every label, the time it started, and a link to the Grafana dashboard of the alert in its environment. `AlertDeliveryFailing` fires when Alertmanager could not deliver to Slack or Discord.

`scripts/verify/check-alert-delivery.sh`, part of `make verify STEPS=charts`, checks the delivery without a workspace: it runs `start.sh` with every combination of addresses through `amtool check-config`, tests the routes with `amtool config routes test`, and then runs Alertmanager against a local server that records what Slack and Discord would receive, adds alerts with `amtool alert add`, and checks the messages, the mention of a critical alert and the inhibition.

## The alerts

| Alert | Severity | What it means | What to do |
| --- | --- | --- | --- |
| `ServiceDown` | critical | Prometheus has not reached a service for 2 minutes. | Read the logs of the service and its container status, start it again, and look at its other alerts once it answers. |
| `AlertDeliveryFailing` | warning | Alertmanager could not deliver a notification to Slack or Discord. | Check the webhook address in the Secret or `.env` and the log of Alertmanager. Read the alerts at http://localhost:9093 meanwhile. |
| `FlowFailureRateHigh` | critical | More than 5% of the flows of one type that ended in the last 30 minutes failed after they were accepted, over at least 20 flows. | Open the JayPay flows dashboard, read the failure reasons, and look at the bank, Kafka and the service that fails the step. |
| `FlowsNotFinishing` | critical | A flow type ended at least 10 flows in 30 minutes and finished none. | Treat it as an outage of that flow: check the services of the flow and the bank, and the refusal and failure reasons on the dashboard. |
| `FlowRefusalRateAboveUsual` | warning | More than 10% of the flows of one type were refused in 30 minutes, more than twice the share of the last day, over at least 20 flows. | Read the refusal reasons on the dashboard. A new reason or one reason that grew points to a check, a limit or a partner that changed. |
| `SettlementPayoutsStopped` | critical | Settlement pays no merchant because the ledger did not reconcile or could not be read. | Find why the ledger does not reconcile, fix it, and have an admin lift the payout stop. |
| `PaidPaymentNotPaidOut` | warning | A paid payment has waited for its payout to the merchant longer than its schedule. | Open the Payouts page of the admin console and act on the reason it lists. |
| `PayoutProcessingOverdue` | warning | The bank has processed payouts for longer than `PAYOUT_PROCESSING_ALERT_SECONDS`. | Each settlement run asks the bank again. Ask the bank about the payouts on the Payouts page when it lasts. |
| `PayoutNeedsReview` | warning | Nobody could ask the bank about payouts for longer than `PAYOUT_UNANSWERED_REVIEW_SECONDS`. | Close each payout as paid or not paid on the Payouts page, with the evidence of the bank. |
| `PayoutPaidDespiteRefusal` | warning | The bank refused payouts and still moved their money. | Acknowledge each payout on the Payouts page after you confirmed the money with the bank. |
| `PayoutClosedButPaid` | critical | The bank paid payouts that a person had closed as not paid. | The merchant was paid twice. Claim the money back and end the payout on the Payouts page. |
| `PaymentDebitDoesNotMatchTheLedger` | critical | The ledger refused the payout of paid payments, so nothing was sent to the bank. | Compare the payment with the ledger for the reason given, and correct the ledger or the payment before the payout is asked again. |
| `MerchantPaymentsDoNotReconcile` | critical | The payments of merchants do not reconcile with the ledger and the payouts, and their payouts are held. | Read `GET /settlement/merchant-reconciliation`, find the difference, and resolve the mismatch. |
| `MerchantMismatchUnresolved` | warning | A mismatch between the payments and the ledger has stayed open too long. | Resolve the mismatch that `GET /settlement/merchant-reconciliation` lists. |
| `MerchantsNotReconciled` | warning | No payment-service reconciled the merchants for 15 minutes past the schedule. | Check that payment-service runs and can read its database and the ledger. |
| `LedgerDoesNotReconcile` | critical | The ledger does not match the wallets. | Find the wallet and the entries that differ on the dashboard and in money-service, and stop the flow that moved money past the ledger. |
| `LedgerEntryUnbalanced` | critical | Ledger entries have lines that do not add up to 0. | Find the entries and the flow that wrote them, and post a correcting entry. |
| `LedgerNotReconciled` | critical | No money-service reconciled the ledger for 5 minutes. | Check that money-service runs and reaches its database, because the other ledger alerts read an old answer. |
| `BankTransferNotConfirmed` | warning | A payout or a bank transfer has waited for the bank to confirm it. | Ask the bank about the transfer and follow the flow it belongs to. |
| `DirectTopUpNotCleared` | warning | A top-up that no bank transfer brought has been open in `DIRECT_TOP_UP_CLEARING` for more than an hour. | Settle it under Direct top-ups on the Reviews page: as received by the bank with the line of the statement, or written off. |
| `RechargeHeldInSuspense` | warning | The amount of a failed top-up waits in `RECHARGE_SUSPENSE` because the bank has not said whether it refunded the charge. | Ask the bank about the charge and settle the top-up on the Reviews page. |
| `RechargeRollbackUnconfirmed` | warning | Top-ups have a rollback the bank has not confirmed. | Ask the bank about the refund of each top-up. |
| `RechargeNeedsReview` | warning | Top-ups wait for a person: their refund is still unknown after the bank was asked for the last time, or the bank refused their charge although the money moved. | Settle each top-up on the Reviews page with a reason code and the evidence of the bank. |
| `OutboxMessageWaits` | warning | A message of a service has waited in `outlast_outbox`, so a saga step or an event is not delivered. | Check Kafka and the dispatcher of the service. |
| `RechargeNoticesWait` | warning | A wallet event has waited more than five minutes to be read for the recharge notices, so `wallet-recharged` is behind. | Check Kafka, then `outlast_projection` of money-service for the part that is behind and its `last_error`. |
| `RechargeNoticesStopped` | warning | A part of the recharge notices failed its last read for five minutes. The notices of the members of that part wait, in order. | Read `last_error` of the rows `wallet-recharged-notices/N-of-4` in `outlast_projection`. It goes on by itself when Kafka takes the records. |
| `DeadlineOverdue` | warning | A deadline has not completed long after it was due. | Check the workers of the service and the error of the deadline on the Reviews page. |
| `WalletRechargedSetAside` | warning | Credited top-ups were set aside for more than an hour and not sent again. | Remove the reason Kafka refused them, then send each again on the Reviews page. |
| `DeadlineFailed` | warning | Deadlines used all their attempts. | Run each again or cancel its call on the Reviews page. |
| `RemittanceSweepGaveUp` | warning | Remittances are unfinished and the sweep no longer tries them. | Try each again or refund it from the review list. |
| `RemittanceBankStillProcessing` | warning | Remittances wait for a transfer the bank still processes for longer than `REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS`. | Ask the bank, then close each as paid or not paid with a reason and a reference. |
| `RemittanceBankNotReached` | warning | Remittances wait for a transfer whose inquiry has not reached the bank. | Check banking-service and the bank, then close each as paid or not paid with a reason and a reference. |
| `RemittanceBankAnswerMismatch` | warning | Remittances completed although the bank refused their transfer, because its money moved. | Confirm each with the bank. |
| `RemittanceRefundedButPaid` | critical | Remittances were refunded and the bank then paid the receiver. | Claim the money back from the receiver and acknowledge each remittance with a reason and a reference. |
| `PaymentSweepGaveUp` | warning | Payments are unfinished and the sweep no longer tries them. | Try each again by hand from the review list. |
| `BankTransferRefusedButMoved` | warning | The bank refused transfers although their money moved. | Make sure the flow that sent each transfer treats it as paid. |
| `GatewayRateLimitFailedOpen` | warning | The gateway let requests through uncounted because the rate limit service failed. | Check the rate limit service of the gateway. |
| `FlowStepsDropped` | warning | A service dropped flow steps, so the Event flow page misses them. | Check Kafka and the reason label. The metric `jaypay_flow_steps_total` still counts the steps. |
| `WorkerPanicked` | warning | A worker panicked and went on, so what it worked on failed and is tried again. | Read the panic in the log of the service and fix its cause. |
| `DatabasePoolFull` | warning | A service has had every connection of its pool in use for 2 minutes, so its next requests wait for one. | Read `db_pool_wait_seconds` and the slow requests of the service. Raise `DATABASE_POOL_SIZE` of the service only when PostgreSQL has connections left, see `docs/services.md`. |
| `ServiceRefusedWork` | warning | A service refused requests with 503 `SERVICE_BUSY` in the last 10 minutes, because it worked on as many as `WORK_AT_ONCE` allows. No service sends a refused request again, the traffic generator of `make load` does. | Read `http_work_at_once` and `http_server_requests_seconds` of the service. When the requests got slow, find what they wait for, most often the database, see `DatabasePoolFull`. When they are as fast as before, the service gets more traffic than one instance carries: add an instance before raising `WORK_AT_ONCE`, which costs memory. |
| `DatabaseConnectionNotGiven` | warning | Callers of a service got no database connection within `DATABASE_POOL_WAIT_MS`. With a full pool the requests among them were answered with 503 `DATABASE_BUSY`, and with a PostgreSQL that did not answer with 503 `DATABASE_UNAVAILABLE`. | Check that PostgreSQL answers. If it does, find what holds the connections: a slow statement, a transaction that waits for a lock, or more traffic than the pool is sized for. |
| `DatabaseLockNotGiven` | warning | Statements of a service ended with SQLSTATE `55P03` because a lock was not given within `DATABASE_LOCK_WAIT_MS`. The requests among them were answered with 503 `RECORD_BUSY` and changed nothing. | Find the transaction that holds the row: `pg_stat_activity` shows a session that is `idle in transaction` or runs a slow statement, and `pg_locks` what it holds. A few on one busy record are callers that arrived together and try again. Many across records ask for a longer wait or a shorter transaction. |
| `DatabaseDeadlock` | warning | PostgreSQL ended a transaction of a service with SQLSTATE `40P01` to break a deadlock. The request was answered with 503 `RECORD_BUSY` and changed nothing. | Read the PostgreSQL log, which names both statements. Two transactions took the same rows in opposite order, which the order in `docs/services.md` forbids: fix the one that breaks it. |
| `DatabaseStatementTimedOut` | warning | PostgreSQL ended a statement of a service with SQLSTATE `57014`, because it ran longer than `DATABASE_STATEMENT_MS`, 10 seconds unless set. What the statement belonged to failed and changed nothing. | Read the log of the service for the failure and the PostgreSQL log for the statement. Make the statement read less, see the retrospectives of #457 and #451. Raise the limit only for the one job that needs it, in its transaction, as the comparison of the bank balance does. |
| `DatabaseTransactionOpenLong` | warning | The oldest transaction in the database of a service has been open for more than 60 seconds, for 5 minutes. PostgreSQL removes no dead row that is younger than it, in any table of that database, so the queue tables slow down. | `SELECT pid, usename, application_name, state, xact_start, left(query, 80) FROM pg_stat_activity WHERE xact_start IS NOT NULL ORDER BY xact_start` in that database. A session of a service cannot stay that long, so it is a tool or a person: end it with `SELECT pg_terminate_backend(pid)` when it is not needed. |
| `QueueTableDeadRows` | warning | `outlast_outbox`, `outlast_deadline` or `outlast_inbox` of a service has held more than 100,000 dead rows for 10 minutes. Each claim of a row passes them. | Look for `DatabaseTransactionOpenLong` first, which keeps autovacuum from removing them. Without one, read `last_autovacuum` of the table in `pg_stat_user_tables`, and run `VACUUM` on the table by hand when autovacuum does not reach it. |
| `RefundNotRecorded` | warning | A refund has waited more than 15 minutes for the ledger to record it. | Check that payment-service reaches money-service, and read the refund in `GET /settlement/refunds?status=REQUESTED`. The sweep asks again every minute. |
| `RefundAwaitingApprovalTooLong` | warning | A refund over the limit of a day of its merchant has waited more than an hour for an operator. | Approve or refuse it from `GET /settlement/refunds?status=AWAITING_APPROVAL`. |
| `RefundHasNoWalletToReceiveIt` | warning | Refunds wait because the payer has no wallet to receive them. | Ask again or close each from `GET /settlement/refunds?status=NO_WALLET_TO_RECEIVE`. |
| `MerchantBalanceNegativeTooLong` | warning | Merchants have owed more for refunds than their sales cover for longer than allowed, and no payout reaches them. | Read `GET /settlement/negative-balances` and collect from the merchant. |
| `WebhookDeliveriesFailed` | warning | Webhook deliveries to merchants failed after their last attempt in the last 24 hours. | Have the merchant fix its address, then resend from `GET /settlement/webhook-deliveries?status=FAILED`. |
| `BankClaimsDoNotReconcile` | critical | The open claims on the bank differ from the balance of `PAID_AHEAD_OF_BANK`, so money paid ahead of the bank is not followed by a claim. | Find the refund that was paid without a claim or the claim without a payment in money-service, and post a correcting entry. |
| `MemberAccountNotSettled` | warning | Members signed up without an account that the sign-in service confirmed, and the check gave up. | Check them again from the Pending accounts page of the admin console. |
| `RechargeWaitsForAddress` | warning | Top-ups have been out of the region total for 15 minutes because the address of their member could not be read. | Read `GET /money/query/recharges-waiting-for-address`. Bring membership-service back or give the member an address, and the top-up is added at the next try. Close one that will never have an address with `POST /money/query/recharges-waiting-for-address/{messageId}/close` and a reason. |
| `KafkaRecordParked` | warning | A Kafka reader parked a record its handler does not take and went on, so the read model of that service misses it. Fires on the first one, for each service. | Read the Parked records page of the admin console, or `GET /money/query/parked-records` and `GET /flows/parked-records`. The row names the error. Fix the cause and process the record again, or close it with a reason. |
| `ApprovalWaitsLong` | warning | An action of staff on money has waited more than 4 hours for approval. | Approve, refuse or cancel it on the Approvals page before it expires. |
| `ApprovalNotCarriedOut` | warning | An approved action of staff on money has not run for 10 minutes, because the sweep that carries it out keeps failing. | Read the log of the service for the failure of the sweep, and the action on the Approvals page. |
| `BankStatementDifferencesUnresolved` | critical | The statement of the bank and the bank transfers differ, and the differences are unresolved. | Resolve each on the Bank statement page of the admin console, with its reason and its evidence. |
| `BankStatementNotReconciled` | warning | Closed days have had no reconciled statement of the bank for 6 hours. | Check whether the bank issued the statement and whether banking-service reached it, and read the statement that did not add up. |
| `BankBalanceDifferencesUnresolved` | critical | The `BANK` account of the ledger and the balance of the bank differ, and the differences are unresolved. | Resolve each on the Bank statement page of the admin console, with its reason and its evidence. |
| `BankBalanceNotCompared` | warning | Days have had no comparison of the `BANK` account with the balance of the bank for 6 hours. | Reconcile the statement of the day first, and check that money-service reaches banking-service. For a day that is `LEDGER_NOT_READ` on the Bank statement page, look in `pg_stat_activity` for the query that holds the database of money-service. |
| `SettlementReadModelNotAnswering` | warning | The ClickHouse that holds the copies for the reports of the settlement site has not answered payment-service for 5 minutes, so the reports answer 503. | Check the `settlement-clickhouse` workload and its log. Payments and payouts do not read it. |
| `SettlementCopyBehind` | warning | A copy that the reports read is more than 5 minutes old, although ClickHouse copies it every minute. | Read the failure in `GET /settlement/reports/copies`, and check that ClickHouse reaches the PostgreSQL of payment-service. |
| `SettlementCopySlow` | warning | A copy took more than 20 seconds of the minute between two copies. | The table has outgrown a whole copy every minute: copy only what changed, as decision 0088 says. |
| `RemittanceRefundRefused` | warning | Remittances wait for a refund of the sender that money-service refuses. | Try each again, or close the refused refund from the review list with the evidence of what was done for the sender. |
