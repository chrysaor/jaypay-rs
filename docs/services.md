# Services

This page describes each of the nine services, the three nginx sites in `frontend/apps` and the gateway. Every service runs the Rust image that this repository builds from `backend/services`, as `infra/docker/service-images.yaml` names it. The values in each table come from `infra/docker/compose.yaml`, `deploy/envs/local/network-policy/calls.yaml` and the code of the services. `make verify` compares the host port, the memory limit and the HTTP calls of every table with those files. Every service also listens on the management port 9080 for health, the liveness and readiness probes and the Prometheus metrics, set once in `backend/libs/common/src/server.rs`. No host port publishes it, and in the cluster only Prometheus reaches it. The host port serves no OpenAPI pages.

In Compose the container `compose-identity` issues the service tokens, see the [runbook](runbooks/compose-identity.md). Services fetch its configuration and public keys over HTTPS, and the gateway, each service and each job process read their tokens from a volume of their own. The issuer has no host port or Kubernetes deployment.

## membership-service

Members of the customer site: sign up, look-up, edits and the customer tokens.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | PostgreSQL `membership`, tables `membership` and `membership_change` |
| Calls | none |
| Called by | `banking-service`, `money-service`, `remittance-service`, `payment-service`, `money-aggregation-service`, `money-query-service`, `wallet-service`, `gateway` |
| Kafka | none |
| Other stores | Vault, KV version 2 mount `kv-v1/data/encrypt`, secret `dbkey`, field `key`, read at startup on the Vault path |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `MEMBERSHIP_KEY_SOURCE`, `VAULT_ADDR`, `VAULT_TOKEN`, `MEMBERSHIP_ENCRYPTION_KEY`, `MEMBERSHIP_KEY_ENVIRONMENT`, `MEMBERSHIP_KEY_FIXTURE`, `MEMBERSHIP_KEY_NAME`, `MEMBERSHIP_KEY_UID`, `CUSTOMER_ACCOUNTS_URL`, `CUSTOMER_ACCOUNTS_REALM`, `CUSTOMER_ACCOUNTS_CLIENT_ID`, `CUSTOMER_ACCOUNTS_CLIENT_SECRET`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. Secrets are `DATABASE_PASSWORD`, `VAULT_TOKEN`, which is `VAULT_MEMBERSHIP_TOKEN` and may only read `dbkey`, `MEMBERSHIP_ENCRYPTION_KEY`, and `CUSTOMER_ACCOUNTS_CLIENT_SECRET`. `CUSTOMER_ACCOUNTS_REALM` is `customer` and `CUSTOMER_ACCOUNTS_CLIENT_ID` is `jaypay-membership-service` unless set. |

The other services call `GET /memberships/{membershipId}` to check that a member exists and is valid. banking-service alone may call `PUT /memberships/{membershipId}/confirmed-bank-account`, which makes a member valid. money-query-service uses the same call to read the member's address. money-aggregation-service calls `GET /memberships/address/{addressName}` to list the members at one address.

- The email is encrypted with AES-GCM before it is stored and decrypted on every read. An unset `MEMBERSHIP_KEY_SOURCE` or `vault` selects Vault. When Vault does not answer, refuses the token or holds no `key` field at startup, the service reads again once a second for up to 120 seconds and then fails to start, see decisions [0029](decisions/archive/0.12.0/0029-membership-service-waits-30-seconds-for-the-key-in-vault.md) and [0039](decisions/archive/0.14.0/0039-a-service-waits-120-seconds-for-its-database-and-for-vault.md).
- The offline AWS rehearsal selects `MEMBERSHIP_KEY_SOURCE=aws`. It requires the injected key, an environment of `dev` or `prod`, and an independent ciphertext fixture from the original writer for that environment. Supply only the fields for the selected source. The service verifies the fixture before opening the database and stops on a missing or invalid key, without falling back to Vault. See [0326](decisions/0326-membership-verifies-the-injected-key-before-starting.md).
- The opt-in `MEMBERSHIP_KEY_SOURCE=kubernetes` uses the projected Kubernetes API token and CA to read one Secret at startup. Set `MEMBERSHIP_KEY_ENVIRONMENT` to `dev` or `prod`, `MEMBERSHIP_KEY_NAME` to a DNS label starting with `membership-key-`, `MEMBERSHIP_KEY_UID` to the approved canonical UUID and `MEMBERSHIP_KEY_FIXTURE` to the independent fixture. The Secret is in `<environment>-membership-keys` and must be immutable and of type `Opaque`, with only the `key` data entry. The service checks the UID and fixture before opening the database. The mode rejects injected keys and Vault settings. Deployed configurations use Vault. See [0330](decisions/0330-membership-reads-one-named-key-at-startup.md).
- The service issues and checks no tokens. Customers sign in at Keycloak, and the gateway checks the token.
- **Responsibility**: the record of each member: sign-up, look-up, edits, and the account at Keycloak that goes with it.
- **Owns**: the tables of the row Database. No other service writes them.
- **Interface**: the endpoints under [membership-service](api-contract.md#membership-service) in the contract. The row Called by names who uses them.
- **Guarantees**: a sign-up with an email address that is already stored goes on with that member and stores no second one. Every change of a member is kept with who made it, see [change-records.md](change-records.md).
- **When something fails**: a member whose account at Keycloak was not made stays `PENDING` and is finished or removed by the background round, see [Sign-up of a member](flow-states.md#sign-up-of-a-member). The service starts only after it accepts the key from the selected source.
- **Read more**: [flow-states.md](flow-states.md#sign-up-of-a-member), [errors.md](errors.md), [limitations.md](limitations.md#membership-service).

## banking-service

Registered bank accounts and firm banking requests against a fake bank.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | PostgreSQL `banking`, tables `approved_remittance`, `admitted_remittance`, `registered_bank_account`, `bank_account_change`, `bank_transfer`, `bank_transfer_closing`, `merchant_bank_account`, `payout_designation`, `payout_batch_attempt`, `payout_batch_bank_evidence`, `payout_batch_delivery`, `payout_batch_cancel_request`, `bank_statement`, `bank_statement_line`, `bank_statement_run`, `bank_statement_schedule`, `bank_statement_difference`, `bank_statement_difference_change`, `bank_statement_issue`, `bank_statement_listed_day`, `bank_statement_list_unanswered`, `bank_statement_disagreement`, `pretend_bank_booking_correction`, `pretend_bank_statement_issue`, `scheduled_job`, `scheduled_job_change` and `scheduled_job_run`, and the views `bank_statement_in_force` and `bank_statement_line_in_force` |
| Calls | `membership-service`, `money-service`, `remittance-service` |
| Called by | `money-service`, `payment-service`, `remittance-service`, `wallet-service`, `gateway` |
| Kafka | none |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `SERVICE_MEMBERSHIP_URL`, `SERVICE_MONEY_URL`, `SERVICE_REMITTANCE_URL`, without which the service does not start, `BANKING_BANK_ANSWER_SECONDS`, `BANKING_TRANSFER_LEASE_SECONDS`, `BANKING_STATEMENT_RECONCILE_AT`, the time of day in the business time zone, `BUSINESS_TIME_ZONE`, the IANA time zone whose midnight starts a business day, `Asia/Tokyo` when it is not set, which also decides the days of the statements and has to equal the one of money-service, `BANKING_STATEMENT_RECHECK_DAYS`, the days back from the last due day on which a reconciled day is asked for again once a day, 5 when it is not set and 0 to 31, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secret is `DATABASE_PASSWORD`. |

The [preparation route](api-contract.md#post-bankingpayout-batchesprepare) and the ledger grant route are always there, and the ordinary transfer route takes a transfer from remittance-service only, decision [0325](decisions/archive/0.23.0/0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md). Banking checks the approved accounts and amount under a row lock when inserting a transfer and taking a sending lease. Only the original insert can record admission. Inquiry remains available.

The limits of the payouts start at zero, see [a new database](runbooks/payouts-by-batch.md#a-new-database-pays-nobody-at-first). For a new ordinary transfer, banking-service reads [the transfer proof](api-contract.md#post-remittancetransfer-proof) from remittance-service. Banking writes `approved_remittance`, `bank_transfer` and `admitted_remittance` in one transaction after matching the terms. The service sends [batches of payouts](flow-states.md#a-batch-of-payouts-at-the-bank) and no single payment, to the simulated bank. The upgrade to 0.23.0 runs under a stop of every payout, in [the order of the rollout](runbooks/payouts-by-batch.md#the-order-of-the-rollout).

banking-service calls membership-service to read the member before it registers an account, and after the store to tell it of the confirmed account and to read the member again. Its worker `tell-of-confirmed-bank-accounts` tells again every 10 minutes of the registrations of the last 24 hours, as a [scheduled job](runbooks/scheduled-jobs.md#the-notices-of-banking-service) that the service starts itself. The workload also names money-service as the destination for grants and for the evidence of a batch. Kubernetes projects a token for that audience in proven mode. The worker `deliver-payout-evidence` tells the ledger what the bank did with a batch, in every environment.

- banking-service owns the company account, `COMPANY_BANK_NAME` and `COMPANY_BANK_ACCOUNT_NUMBER` in `backend/services/banking-service/src/lib.rs`. Every top-up charge goes into it, and every remittance and payout leaves it. No other service names it.
- **Responsibility**: the bank accounts members registered, and every request to the bank: a charge of a top-up, a transfer of a remittance or a payout, and their voids and inquiries. The bank is a fake one inside the service.
- **Owns**: the tables of the row Database, with one row per request to the bank.
- **Interface**: the endpoints under [banking-service](api-contract.md#banking-service) in the contract.
- **Guarantees**: a request with the same id reaches the bank as the same transfer and gets the stored answer. An answer of the bank is on the row before the caller hears it.
- **When something fails**: a request whose answer is not known is asked about at the bank before anything is sent again, see [Bank transfer](flow-states.md#bank-transfer). The statement of the bank is compared with the rows, see [Statement of the bank](flow-states.md#statement-of-the-bank).
- **Read more**: [flow-states.md](flow-states.md#bank-transfer), [testing.md](testing.md), [limitations.md](limitations.md#banking-service).

## money-service

Wallet balances, the direct top-up, and the ledger of every change of a balance and every payout.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | PostgreSQL `money`, tables `payout_budget_limit`, `payout_batch_input`, `payout_batch_draft`, `payout_batch`, `payout_batch_item`, `payout_batch_reservation`, `payout_batch_evidence`, `payout_batch_work`, `payout_batch_recheck`, `payout_batch_hold_release`, `payout_batch_wait`, `payout_usage`, `payout_total_limit`, `payout_merchant_limit`, `payout_batch_limit_request`, `payout_batch_limit_receipt`, `wallet`, `wallet_change`, `ledger_entry`, `ledger_line`, `ledger_command`, `ledger_fact`, `ledger_top_up_opened`, `account_balance`, `account_balance_recount`, `bank_balance_comparison`, `bank_balance_difference`, `bank_balance_difference_change`, `bank_balance_sum_verification`, `ledger_reconciliation_run`, `ledger_reconciliation_finding`, `ledger_reconciliation_total`, `ledger_reconciliation_merchant_difference`, `ledger_kept_sum`, `ledger_account_sum`, `ledger_seal`, `payment_refund`, `outlast_outbox`, `outlast_inbox`, `outlast_deadline`, `outlast_event`, `outlast_projection`, `outlast_saga`, `ledger_adjustment`, `ledger_adjustment_request`, `staff_alone_action`, `bank_claim`, `approval_request`, `scheduled_job`, `scheduled_job_change`, `scheduled_job_run` and `approval_decision`, signed in as `money_service`, which owns none of them. The one-shot `money-bootstrap`, as the administrator, and `money-migrate`, as `money_migrator`, prepare the schema before the service starts, Jobs of the same names in a cluster |
| Calls | `membership-service`, `banking-service` |
| Called by | `banking-service`, `remittance-service`, `payment-service`, `money-aggregation-service`, `wallet-service`, `gateway` |
| Kafka | Produces `jaypay.wallet.recharged`, one record for each credited top-up, and `jaypay.ledger.entries`, one record for each posted entry, the events `wallet.recharged` and `ledger.entry-posted` of [events.md](events.md) |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `DATABASE_RECONCILIATION_POOL_SIZE`, the connections of the reconciliation of the ledger, 3 unless set, `KAFKA_BOOTSTRAP_SERVERS`, `SERVICE_MEMBERSHIP_URL`, `SERVICE_BANKING_URL`, `BUSINESS_TIME_ZONE`, the IANA time zone whose midnight starts a business day, `Asia/Tokyo` when it is not set, which also decides the day of `APPROVAL_ALONE_DAILY_LIMIT` and has to equal the one of banking-service, `CASH_STATEMENT_WATCHED_DAYS`, the days before the newest listed day on which a pinned statement of the bank is verified again, 5 when it is not set and 0 to 31, which has to equal `BANKING_STATEMENT_RECHECK_DAYS` of banking-service, `APPROVAL_SECOND_PERSON_ABOVE`, `APPROVAL_ADMIN_ABOVE` and `APPROVAL_ALONE_DAILY_LIMIT`, the amounts of the approval of decision [0077](decisions/archive/0.15.0/0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md), required and without a default, `APPROVAL_WAITS_AT_MOST_SECONDS`, after which a request that waits expires, 604800 when it is not set, `LEDGER_HOLDS_OPEN`, `true` once every instance runs a release that leaves held money alone and not set before, so that no hold is opened, `BANK_BALANCE_COMPARISON`, `false` to keep an instance from comparing the bank balance, verifying its sums and revising its days, on unless it is `false`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secret is `DATABASE_PASSWORD`. |

- **Responsibility**: the wallet balance of each member and the ledger with two sides for every move of money. The saga of a top-up is wallet-service's, whose steps it records. `top_up_retirement` stays until 0.25.0, because 0.23.0 reads it at its start. This release does not read it.
- **Owns**: the tables of the row Database. Every other service changes a balance only through its endpoints.
- **Interface**: the endpoints under [money-service](api-contract.md#money-service) in the contract.
- **Balance rows**: the wallet of a member has its balance in `wallet`, and what a merchant is owed has a row in `account_balance`, found by the type, the owner and the currency of the account. The code that writes an entry changes these rows in the transaction of the entry, the row of the wallet first and then the rows of the merchants in the order of their owner. Every other account is the sum of its lines. `wallet.reserved` is what the open holds of `ledger_hold` set aside, and a debit of a wallet takes only `balance - reserved`. A row that differs from its lines is reported by `GET /ledger/reconciliation`, raises `AccountBalanceRowDiffersFromItsLines` after 10 minutes, and a staff member sets it to the sum of its lines with `POST /ledger/account-balances/recount`, which `account_balance_recount` records. The open items of a clearing or suspense account are listed one by one with their age by `GET /ledger/open-items`. No command decides on the row of a merchant yet, see decision [0129](decisions/archive/0.18.0/0129-the-code-of-the-ledger-keeps-the-balance-row-of-a-merchant-and-no-trigger-does.md).
- **Commands**: a change of a wallet is one of the commands `TOP_UP`, `CREDIT`, `DEBIT_TO_BANK`, `TRANSFER_TO_BANK`, `PAYMENT`, `REFUND` and `REVERSAL`, the void of a credit or a debit, and a change of the ledger alone is one of `PAYOUT`, `PAYOUT_CONFIRMATION`, `TRANSFER_CONFIRMATION`, `PAYMENT_REFUND`, `PAYMENT_REFUND_VOID`, `BANK_CLAIM_ANSWER`, `BANK_CLAIM_PAID_TWICE`, `BANK_CLAIM_RECOVERY`, `ADJUSTMENT` and `DIRECT_TOP_UP_SETTLEMENT`. `HOLD_OPEN` and `HOLD_RELEASE` change what a wallet reserves, write no entry and so name no entry key, `HOLD_CAPTURE` takes what a hold reserved from the wallet and names the one entry it wrote, and `HOLD_EXPIRE` is the release that money-service itself records, as the caller, for a hold past its time. Each leaves one row in `ledger_command` under its request id, payment id or entry key, with the service or the staff member that sent it, a fingerprint of its payload, its result and the keys of its ledger entries, decision [0128](decisions/archive/0.18.0/0128-a-command-to-the-ledger-is-recorded-with-a-fingerprint-of-its-payload.md), and what it was checked against outside the fingerprint, the fee of a payout, decision [0146](decisions/archive/0.19.0/0146-a-payout-keeps-the-fee-it-was-checked-against-outside-its-fingerprint.md).
- **Guarantees**: a change with the same request id is applied once, and the same id with another payload is refused. A caller that lost an answer asks for the recorded result, see [`GET /ledger/commands/{scope}/{businessId}`](api-contract.md#get-ledgercommandsscopebusinessid). A debit larger than the balance is refused. Every change of a balance has its entries in the ledger in the same transaction, and the reconciliation compares the two every 30 minutes and before the merchants are paid.
- **Payments of a payout batch**: the worker `post-the-payments-of-batches` runs in `money-service-jobs`, a second process of this service that the command `jobs` starts, decision [0291](decisions/archive/0.23.0/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md). It makes [a batch from its draft](flow-states.md#the-draft-of-a-batch) and does [the work on the payments of a batch](flow-states.md#the-work-on-the-payments-of-a-batch) in parts of up to 1,000 payments under a lease, and calls no other service. The service takes the evidence of the bank also while this process is down.
- **When something fails**: a change whose caller got no answer is repeated under its request id and applied once. An entry that cannot be posted is listed for a person, see [runbooks/entry-not-posted.md](runbooks/entry-not-posted.md), and an action on money above an amount needs a second person, see [runbooks/approval-by-amount.md](runbooks/approval-by-amount.md).
- **Read more**: [Ledger](flow-states.md#ledger), [Balance of the bank](flow-states.md#balance-of-the-bank), [observability.md](observability.md#metrics-of-money-service), [limitations.md](limitations.md#money-service).

## remittance-service

Sends money from one member's wallet to another member or to a bank account.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m`. The process held 3 MiB after the smoke test |
| Database | PostgreSQL `remittance`, tables `remittance`, `review_action`, `approval_request`, `approval_decision`, `remittance_ledger_to_compare`, `remittance_ledger_place`, `remittance_ledger_pass`, `remittance_ledger_lap`, `remittance_ledger_finding`, `remittance_ledger_finding_action`, `scheduled_job` and `scheduled_job_change` |
| Calls | `membership-service`, `banking-service`, `money-service` |
| Called by | `gateway`, `banking-service` |
| Kafka | Produces `jaypay.flow.events`, one record for each step of a remittance |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `KAFKA_BOOTSTRAP_SERVERS`, `REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS`, `APPROVAL_SECOND_PERSON_ABOVE`, `APPROVAL_ADMIN_ABOVE` and `APPROVAL_ALONE_DAILY_LIMIT`, the amounts of the approval of decision [0077](decisions/archive/0.15.0/0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md), required and without a default, `APPROVAL_WAITS_AT_MOST_SECONDS`, after which a request that waits expires, 604800 when it is not set, `SERVICE_MEMBERSHIP_URL`, `SERVICE_BANKING_URL`, `SERVICE_MONEY_URL`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secret is `DATABASE_PASSWORD`. |

remittance-service calls `GET /memberships/{membershipId}` on membership-service to check the sender and the receiving member. It calls `POST /money/decrease`, `POST /money/increase` and `POST /money/refund` on money-service to take the amount from the sender, to give it to the receiving member, and to refund it, and `POST /ledger/transfers/confirm` once the bank confirmed a transfer. It calls `POST /banking/info`, `POST /banking/firmbanking/request` and `POST /banking/firmbanking/inquire` on banking-service to check the target account, to send the transfer and to ask the bank about a transfer that was sent and not settled. Before a refund by hand it calls `POST /money/increase/void` on money-service or `POST /banking/firmbanking/void` on banking-service. When money-service answers that it cannot post the entry of a debit or a credit, it calls `POST /money/decrease/void` or `POST /money/increase/void` and the void decides how the step ends. The code is in `backend/services/remittance-service`, in the layers `domain`, `application` and `adapter`, and the HTTP server, the HTTP client, the database pool, the Kafka producer, the management port, the metrics and the logs come from `backend/libs/common`.

- **Responsibility**: a remittance from the wallet of one member to another member or to a bank account, from the request to its end.
- **Owns**: the tables of the row Database. It holds no balance: money-service and banking-service do the moves.
- **Interface**: the endpoints under [remittance-service](api-contract.md#remittance-service) in the contract.
- **Guarantees**: a request with the same id makes one remittance, and each move of it is sent under an id of its own, so a repeat moves nothing twice. A remittance that failed after the debit gets its money back once.
- **When something fails**: the sweep carries a remittance on from its stored state. One whose outcome at the bank stays unknown goes to review, where a person closes it with a reason, see [Remittance](flow-states.md#remittance).
- **Check against the ledger**: the worker `check-remittances-against-the-ledger` runs in `remittance-service-jobs`, a second process of this service that the command `jobs` starts, decision [0267](decisions/archive/0.23.0/0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md). It looks every minute at the row of its job in `scheduled_job`, starts a pass when none started in the hour that began at a quarter past, none is open and the check is not paused, with the contract `jobs` of `backend/libs/common`, and goes on with the one open pass a step at a time under a lease. The pass walks the new entries of remittances in the journal, compares the listed remittances with the ledger and stops and mends nothing. The worker `watch-the-check-against-the-ledger` of every instance of the service reads the gauges of the check every minute. The first runs on the pool of 2 of its process and the second on the pool of the service, each holds one connection at a time, and the first none while the ledger is asked. The admin console reads the passes and the findings and accepts a finding through `/remittance/ledger-passes` and `/remittance/ledger-findings`, and pauses, resumes and asks for a pass through `/remittance/jobs`. See the [states](flow-states.md#check-of-the-remittances-of-remittance-service-against-the-ledger) and the [runbook](runbooks/remittances-against-the-ledger.md).
- **Read more**: [flow-states.md](flow-states.md#remittance), [testing.md](testing.md), [limitations.md](limitations.md#remittance-service).

## payment-service

Takes payments from member wallets to merchants and pays each merchant once a banking day with one batch.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m`. The process held 3 MiB after the smoke test |
| Database | PostgreSQL `payment`, tables `payment`, `merchant`, `merchant_admission`, `merchant_term_change`, `first_payout_account`, `payout_preparation`, `payout_effect_permit`, `payout_batch`, `payout_batch_payment`, `payout_batch_wait`, `payout_return_walk`, `old_payout`, `payout`, `payout_payment`, `old_payout_handover`, `payout_stop`, `merchant_api_key`, `merchant_api_key_change`, `checkout_session`, `review_action`, `merchant_reconciliation_mismatch`, `merchant_reconciliation_run`, `merchant_reconciliation_schedule`, `merchant_reconciliation_schedule_change`, `refund`, `merchant_refund_control`, `merchant_refund_control_change`, `refund_approval`, `payment_ledger_pass`, `payment_ledger_finding`, `payment_ledger_finding_action`, `payment_ledger_late_debit`, `payment_ledger_late_refund`, `payment_ledger_late_payout`, `payment_ledger_lap`, `scheduled_job`, `scheduled_job_change`, `scheduled_job_run`, `outlast_outbox`, `webhook_endpoint`, `webhook_endpoint_change`, `webhook_event`, `webhook_delivery`, `webhook_delivery_action`, `approval_request` and `approval_decision` |
| Calls | `banking-service`, `membership-service`, `money-service` |
| Called by | `gateway` |
| Kafka | Produces `jaypay.flow.events`, one record for each step of a payment, of its settlement and of a refund |
| Other stores | `settlement-clickhouse`, the ClickHouse that copies payments, payouts and the ledger from PostgreSQL, read for the reports of the settlement site |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `KAFKA_BOOTSTRAP_SERVERS`, `BUSINESS_TIME_ZONE`, the IANA time zone whose midnight ends the payments of a payout day and whose 9:00 begins the payouts, `Asia/Tokyo` when it is not set, which has to equal the one of money-service, `PAYMENT_MERCHANT_RECONCILE_EVERY_SECONDS`, `PAYMENT_NEGATIVE_BALANCE_OVERDUE_AFTER_SECONDS`, `PAYMENT_PAYOUTS_RUN_IN`, the process that [pays the merchants](runbooks/scheduled-jobs.md#where-the-payouts-run), `service` when it is not set or `jobs`, `PAYMENT_REFUND_LIMIT_PER_PAYMENT`, `PAYMENT_REFUND_WINDOW_DAYS`, `PAYMENT_WEBHOOK_ENCRYPTION_KEY`, `PAYMENT_WEBHOOK_PRIVATE_ADDRESSES_ALLOWED`, `APPROVAL_SECOND_PERSON_ABOVE`, `APPROVAL_ADMIN_ABOVE` and `APPROVAL_ALONE_DAILY_LIMIT`, the amounts of the approval of decision [0077](decisions/archive/0.15.0/0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md), required and without a default, `APPROVAL_WAITS_AT_MOST_SECONDS`, after which a request that waits expires, 604800 when it is not set, `SERVICE_BANKING_URL`, `SERVICE_MEMBERSHIP_URL`, `SERVICE_MONEY_URL`, `SETTLEMENT_READ_MODEL_URL` and `SETTLEMENT_READ_MODEL_PASSWORD`, the address of `settlement-clickhouse` and the password of its user `settlement_site`, both required, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secrets are `DATABASE_PASSWORD`, `PAYMENT_WEBHOOK_ENCRYPTION_KEY` and `SETTLEMENT_READ_MODEL_PASSWORD`. |

Payment-service pays each merchant once a banking day by one transfer, see [its batches](flow-states.md#batches-of-the-payouts-in-payment-service), and in no other way, decision [0323](decisions/archive/0.23.0/0323-the-sender-of-one-payout-for-each-payment-is-deleted.md). `payout_preparation` marks the payments whose payout was started for a batch, with `batch_source` since migration 0080.

payment-service calls `GET /memberships/{membershipId}` on membership-service to check the paying member and the merchant. It calls `POST /money/decrease` on money-service to take the price from the paying member's wallet, naming the merchant and the fee for the ledger, `POST /money/decrease/void` to void that debit when a person closes a payment in review, the [routes of the batches](api-contract.md#post-ledgerpayout-batches) to pay the merchants, `POST /ledger/refund-decisions` for each refund, `POST /ledger/refunds/void` before a staff member closes one, `GET /ledger/reconciliation` before a run of `pay-merchants-by-batch` pays anything, `GET /ledger/merchants` for the reconciliation of each merchant, and `POST /ledger/payment-records`, `POST /ledger/refund-records` and `GET /ledger/payment-entries` for the check of the payments against the ledger. It calls `GET /banking/account/{membershipId}` on banking-service for the merchant's funding account, `GET /banking/payout-accounts/{merchantId}` for the account a batch goes to and for whether a merchant has one after its own request for a first one had no known end, `POST /banking/info` to ask the bank about that account when a member is admitted as a merchant, and `POST /banking/payout-batches/prepare` and `/inquire` for a batch. The code is in `backend/services/payment-service`, in the layers `domain`, `application` and `adapter`, and the HTTP server, the HTTP client, the database pool, the Kafka producer, the management port, the metrics and the logs come from `backend/libs/common`.

- **Responsibility**: a payment from a member to a merchant, the checkout session and API keys of a merchant, refunds, webhooks to merchants, and the settlement that pays each merchant out.
- **Owns**: the tables of the row Database.
- **Interface**: the endpoints under [payment-service](api-contract.md#payment-service) in the contract, for the customer site, for the server of a merchant and for the settlement site.
- **Guarantees**: a request with the same id, or the same order number of a merchant, makes one payment with one debit. A payout is recorded in the ledger before the bank is asked, and a merchant whose books do not agree with the ledger is not paid.
- **When something fails**: the sweep ends a payment that stopped, and a run of `pay-merchants-by-batch` goes on from the stored batch. A batch whose outcome the bank does not prove is held for two people. Payouts stop when the reconciliation of the ledger is off.
- **Check against the ledger**: the worker `check-payments-against-the-ledger` runs in `payment-service-jobs`, a second process of this service that the command `jobs` starts, decision [0267](decisions/archive/0.23.0/0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md). It goes on, every minute, with the one open pass that walks the new entries of the journal and compares the new payments and refunds and the open ones with what the ledger recorded of them. Before that it looks at the row of the job in `scheduled_job` and starts a pass when none started in the hour of the clock that runs, which begins at half past, none is open and the check is not paused, with the contract `jobs` of `backend/libs/common`. A pause asks the open pass to stop, and it ends `INCOMPLETE`. A pass stops nothing, and no payout waits for it. An open finding about a payout stops its merchant from the next run that pays the merchants. An operator accepts a finding as it is shown, one about a payout only with the role `settlement-manager` too, which is kept in `payment_ledger_finding_action`.
- **Read more**: [Payment](flow-states.md#payment), [Check of the payments against the ledger](flow-states.md#check-of-the-payments-against-the-ledger), [Settlement and payout](flow-states.md#settlement-and-payout), [Refund](flow-states.md#refund), [Webhook to a merchant](flow-states.md#webhook-to-a-merchant), the runbooks [settlement](runbooks/settlement.md), [payout-stop](runbooks/payout-stop.md), [merchant-reconciliation](runbooks/merchant-reconciliation.md), [payments-against-the-ledger](runbooks/payments-against-the-ledger.md) and [refund-controls](runbooks/refund-controls.md), [limitations.md](limitations.md#payment-service).

## money-aggregation-service

Sums the wallet balances of the members at one address. It is the first service in Rust.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m`. The process held 4 MiB after 3,200 requests |
| Database | none |
| Calls | `membership-service`, `money-service` |
| Called by | `gateway` |
| Kafka | none |
| Other stores | none |
| Configuration | `SERVICE_MEMBERSHIP_URL`, `SERVICE_MONEY_URL`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. It has no secret. |

money-aggregation-service calls membership-service to list the members at an address and money-service to read their balances. The code is in `backend/services/money-aggregation-service`, and the HTTP server, the HTTP client, the management port, the metrics and the logs come from the crate `backend/libs/common` that every Rust service shares.

- **Responsibility**: the sum of the wallet balances of the members at one address, computed at each request.
- **Owns**: nothing.
- **Interface**: one endpoint, under [money-aggregation-service](api-contract.md#money-aggregation-service) in the contract.
- **Guarantees**: the sum is of the balances as money-service answers them at that moment.
- **When something fails**: the request answers 503 when either service it calls does not answer or answers what it cannot read.
- **Read more**: [observability.md](observability.md#logs-traces-and-metrics-of-a-service).

## money-query-service

Read model of the money that saga top-ups added per address, kept in PostgreSQL.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | PostgreSQL `money_query`, tables `region_total`, `region_daily_total`, `recharge_waiting_for_address`, `outlast_inbox`, `kafka_parked_record`, `scheduled_job`, `scheduled_job_change` and `scheduled_job_run` |
| Calls | `membership-service` |
| Called by | `gateway` |
| Kafka | Consumes `jaypay.wallet.recharged` in the group `money-query-service`, the event `wallet.recharged` of [events.md](events.md) |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `KAFKA_BOOTSTRAP_SERVERS`, `SERVICE_MEMBERSHIP_URL`, `SCHEDULED_JOBS_HERE`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secret is `DATABASE_PASSWORD`. |

money-query-service calls `GET /memberships/{membershipId}` on membership-service to read the address of the member of each top-up. When membership-service fails or does not answer, it asks again every 2 seconds for 15 seconds, and the records behind wait. After that time, and at once for a member that does not exist or has no address, it keeps the top-up in `recharge_waiting_for_address` with the reason and goes on. Every 30 seconds a worker asks again for the top-ups that wait, each after 30 seconds, then 1 minute, doubling up to 1 hour, and adds a top-up to the total in the transaction that marks its row as added. A staff member can close a row with a reason, and a closed top-up is never added. The gauge `jaypay_recharges_waiting_for_address` counts the rows that wait, and the alert `RechargeWaitsForAddress` fires when it stays above 0 for 15 minutes. The code is in `backend/services/money-query-service`, see decisions [0014](decisions/archive/0.10.0/0014-money-query-service-counts-region-totals-in-postgres-from-zero.md) and [0104](decisions/archive/0.16.0/0104-a-top-up-without-an-address-waits-in-a-table-of-money-query-service.md).

- **Responsibility**: the total that saga top-ups added per address, kept as a read model.
- **Owns**: the tables of the row Database.
- **Interface**: twelve endpoints, under [money-query-service](api-contract.md#money-query-service) in the contract, and the Kafka topic of the row Kafka.
- **Scheduled job**: `forget-handled-recharges` deletes the records of `outlast_inbox` older than 30 days. In a cluster the CronJob `money-query-service-forget-handled-recharges` starts the image with that command at five minutes past every hour, and the service starts it itself where `SCHEDULED_JOBS_HERE` is `true`, as in Compose, decision [0268](decisions/archive/0.23.0/0268-one-scheduled-job-is-started-by-a-cronjob-and-a-service-without-one-starts-it-itself.md).
- **Guarantees**: each top-up is counted once, because its message id and the total change in one transaction.
- **When something fails**: a record that is not a whole top-up, or that PostgreSQL refuses, is parked in `kafka_parked_record` at once, and the reader goes on. The totals add amounts, so going on past a record changes no other top-up: the total misses that amount until the record is processed again. `KafkaRecordParked` fires on the first one and the Parked records page of the admin console lists them. While Kafka is away the totals stay behind and catch up afterwards. A top-up whose address cannot be read waits in `recharge_waiting_for_address` and is added later, see [Messages](flow-states.md#messages).
- **Read more**: [message-guarantees.md](message-guarantees.md), [limitations.md](limitations.md#money-query-service).

## event-flow-service

Read model of the flows that move money: it collects the step records of each saga top-up, remittance, payment and settlement and serves the flows to the admin console.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m`. The process held 7 MiB while it read 284,803 records again, which took 141 seconds |
| Database | PostgreSQL `event_flow`, tables `flow_step`, `flow` and `kafka_parked_record` |
| Calls | none |
| Called by | `gateway` |
| Kafka | Consumes `jaypay.flow.events` in the group `event-flow-service`, the event `flow.step` of [events.md](events.md) |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `KAFKA_BOOTSTRAP_SERVERS`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secret is `DATABASE_PASSWORD`. |

The code is in `backend/services/event-flow-service`, in the layers `domain`, `application` and `adapter`, and the HTTP server, the database pool, the Kafka consumer, the management port, the metrics and the logs come from `backend/libs/common`.

The admin console reaches both through `/api/event-flow/` for every staff role.

- **Responsibility**: the steps of each top-up, remittance, payment and settlement, collected from Kafka and shown to the admin console as flows.
- **Owns**: the tables of the row Database. They are a copy for reading: no money depends on them.
- **Interface**: the endpoints under [event-flow-service](api-contract.md#event-flow-service) in the contract, and the Kafka topic of the row Kafka.
- **Guarantees**: a step is stored once per flow, and a flow is deleted 30 days after its newest step.
- **When something fails**: a record that is not a well formed step, or that PostgreSQL refuses, is parked in `kafka_parked_record` at once, and the reader goes on. A flow orders its steps by their type and not by arrival, so a step that is processed later lands in its place, and until then the flow shows one step less or stays in progress. A flow whose records were lost shows fewer steps or stays in progress. The books of the services, not this copy, say what happened to the money.
- **Read more**: [Messages](flow-states.md#messages), [observability.md](observability.md#steps-of-the-flows), [limitations.md](limitations.md#event-flow-service).

## wallet-service

The service that owns the top-up saga, its deadlines and its calls to banking-service and membership-service, see decision [0147](decisions/archive/0.19.0/0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md). Since the handover of [#572](https://github.com/chrysaor/jaypay-rs/issues/572) the gateway sends the two routes customers and staff use for top-ups, `POST /money/increase-eda` and `GET /money/top-ups/{membershipId}`, to it, see decision [0168](decisions/archive/0.20.0/0168-the-gateway-sends-the-top-up-routes-to-wallet-service-and-money-service-starts-no-new-top-up.md). It runs the saga of every new top-up, with its steps on the ledger of money-service, and lists the top-ups money-service started next to its own from the copy that 0.20.0 and 0.21.0 made.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | PostgreSQL `wallet`, which the user `wallet` owns and signs in to, and no database of another service, tables `outlast_outbox`, `outlast_inbox`, `outlast_deadline` and `outlast_saga`, as the outlast version that `backend/Cargo.toml` names defines them, `top_up`, `top_up_review_action`, `top_up_review_pending`, `top_up_owner_check`, `approval_request`, `approval_decision`, `top_up_ledger_pass`, `top_up_ledger_finding`, `top_up_ledger_finding_action`, `top_up_ledger_to_compare`, `top_up_ledger_place`, `top_up_ledger_lap`, `scheduled_job`, `scheduled_job_change` and `kafka_parked_record` |
| Calls | `membership-service`: the member check; `banking-service`: the registered account of the member, the account check, the charge, the question about a charge and the refund; `money-service`: the steps of a top-up on the ledger under `/ledger/top-ups/{requestId}`, the top-ups it opened there, `GET /ledger/top-ups`, the records the ledger keeps of named top-ups, `POST /ledger/top-up-records`, the entries of top-ups its journal got since a place, `GET /ledger/new-top-up-entries`, the entries under named ids, `POST /ledger/top-up-entries-by-request-id`, what the ledger used a `requestId` for, `GET /ledger/request-ids/{requestId}`, and the count of an action a person takes alone, `POST /ledger/staff-alone-actions` |
| Called by | `gateway` |
| Kafka | produces `jaypay.flow.events`, one record for each step of a top-up it runs. It does not produce `jaypay.wallet.recharged`: the credit it sends records the event that money-service tells the topic from, so a top-up is told once. Consumes `jaypay.ledger.entries` in the group `wallet-service`, the event `ledger.entry-posted` of [events.md](events.md), the first reader of the facts of the ledger |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `KAFKA_BOOTSTRAP_SERVERS`, `SERVICE_MEMBERSHIP_URL`, `SERVICE_BANKING_URL`, `SERVICE_MONEY_URL`, `APPROVAL_SECOND_PERSON_ABOVE`, `APPROVAL_ADMIN_ABOVE` and `APPROVAL_ALONE_DAILY_LIMIT`, without which it does not start, and `APPROVAL_WAITS_AT_MOST_SECONDS`, as in money-service, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secret is `DATABASE_PASSWORD`. |

The code is in `backend/services/wallet-service`. The HTTP server, the database pool, the management port, the check of the caller's identity, the metrics and the logs come from `backend/libs/common`.

- **Responsibility**: every new top-up: it reads the registered bank account of the member, checks the member and the account, [claims the request id on the ledger before charging the bank](flow-states.md#how-wallet-service-does-it), and sends each ledger step under that request id. It answers the list of the top-ups of a member, its own and the ones money-service started.
- **Owns**: the tables of the row Database: the saga of each top-up, its waiting calls and its deadline, one row in `top_up` for each top-up it lists, the ids of the facts of the ledger it took and the records it parked.
- **Interface**: [`POST /money/increase-eda`, `GET /money/top-ups/{membershipId}` and `POST /wallet/top-ups`](api-contract.md#wallet-service), the parked records under `/wallet/parked-records`, the Kafka topic of the row Kafka and the management port.
- **Retirement of the old top-ups**: no worker copies the top-ups money-service started. The rows of `top_up` with `copied_status` that the copy of 0.20.0 and 0.21.0 wrote stay, answer the list of a member and a repeated `requestId`, and are compared with nothing. Migration `0020` drops `old_top_up_copy` and `handover_comparison` and refuses a database whose copy was not certified, see [flow-states.md](flow-states.md#retiring-the-old-top-ups).
- **Reviews**: a person settles a top-up of wallet-service that waits on the Reviews page of the admin console, through `GET /wallet/reviews`, `POST /wallet/reviews/{requestId}/resolve` and `/ask-again`, by the rule of the crate `jaypay-top-up-review`, decision [0169](decisions/archive/0.20.0/0169-a-review-of-a-top-up-is-settled-by-what-the-bank-said-and-money-service-finishes-the-reviews-it-holds.md). One action is pending per top-up in `top_up_review_pending`, and what was done and what the bank answered is only added to `top_up_review_action`. The states are in [flow-states.md](flow-states.md#review-of-a-top-up-of-wallet-service).
- **Check against the ledger**: the worker `check-top-ups-against-the-ledger` runs in `wallet-service-jobs`, a second process of this service that the command `jobs` starts, decision [0267](decisions/archive/0.23.0/0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md). It goes on, every minute, with the one open pass that checks the new entries of top-ups in the journal, the top-ups that can still change and the open findings, a step at a time under a lease. Before that it looks at the row of the job in `scheduled_job` and starts a pass when none started in the hour of the clock that runs, none is open and the check is not paused, with the contract `jobs` of `backend/libs/common`. A pause asks the open pass to stop, and it ends `INCOMPLETE`. The worker `watch-the-check-against-the-ledger` of every instance of the service reads the gauges of the check every minute. The check keeps the passes in `top_up_ledger_pass`, what they found in `top_up_ledger_finding`, the top-ups to compare in `top_up_ledger_to_compare` and the place of its walk in `top_up_ledger_place`, and stops and mends nothing. An operator accepts a finding as it is shown, which is kept in `top_up_ledger_finding_action`, see the [states](flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger) and the [runbook](runbooks/wallet-top-ups.md#the-check-of-the-top-ups-against-the-ledger).
- **Guarantees**: a top-up starts once per `requestId`, also when several instances take the same request at once, and a repeat answers the first top-up as it stands. Its workers run in every instance, and a call of a step is made by one of them at a time. A step on the ledger moves the saga by its answer or by the fact of its entry on `jaypay.ledger.entries`, whichever comes first, and only once.
- **When something fails**: a call that gets no answer is sent again, and a deadline ends a top-up the bank does not answer. A credit, hold or release whose answer was lost moves the saga once its fact arrives, and a void, which posts no entry, only by its answer. A record of `jaypay.ledger.entries` it cannot read is parked in `kafka_parked_record`. It reports `DOWN` on `/health/ready` while PostgreSQL does not answer. A top-up the ledger refuses stays `LEDGER_REFUSED` in its saga, and one that needs a person `REVIEW_NEEDED` until a person settles it. A top-up does not start while banking-service does not answer about the registered account, or while money-service does not say whether it used the request id: the request is answered 503 and the same request starts it later.
- **Read more**: [decision 0147](decisions/archive/0.19.0/0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md).

## frontend-web

The customer site, a React app that nginx serves as static files. The browser reaches it and the services through the [gateway](#gateway).

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | `gateway` |
| Kafka | none |
| Other stores | The session in the browser's `localStorage` under `jaypay.session` |
| Configuration | none |

- **Read more**: [frontend/apps/web/README.md](../frontend/apps/web/README.md) has the pages and what each does.

## frontend-admin

The admin console, a React app that nginx serves as static files. The browser reaches it, Keycloak and the services through the [gateway](#gateway).

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | `gateway` |
| Kafka | none |
| Other stores | The staff tokens in memory only. The state, PKCE verifier and return path of a sign-in in progress in the tab's `sessionStorage` under `jaypay.admin.sign-in` |
| Configuration | none |

- **Read more**: [frontend/apps/admin/README.md](../frontend/apps/admin/README.md) has the pages and what each does.

## frontend-partner

A test site of a partner company, a React app that nginx serves as static files. It shows that a JayPay account signs a member in on another site, over OpenID Connect and over SAML. The browser reaches it and the partner realm of Keycloak through the [gateway](#gateway).

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | `gateway` |
| Kafka | none |
| Other stores | The tokens in memory only. The state, PKCE verifier and return path of a sign-in in progress in the tab's `sessionStorage` under `jaypay.partner.sign-in.oidc` and `jaypay.partner.sign-in.saml` |
| Configuration | none |

- **Read more**: [frontend/apps/partner/README.md](../frontend/apps/partner/README.md) has the pages and what each does.

## frontend-settlement

The settlement site, a React app that nginx serves as static files, for the staff who run settlement. The browser reaches it, the staff realm of Keycloak and payment-service through the [gateway](#gateway).

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | `gateway` |
| Kafka | none |
| Other stores | The staff tokens in memory only. The state, PKCE verifier and return path of a sign-in in progress in the tab's `sessionStorage` under `jaypay.settlement.sign-in` |
| Configuration | none |

- **Read more**: [frontend/apps/settlement/README.md](../frontend/apps/settlement/README.md) has the pages and what each does.

## frontend-shop

The demo shop, Third Shelf Coffee Goods, a React app that nginx serves as static files. It stands for the site of a company outside JayPay that takes JayPay payments. The browser reaches it and [shop-server](#shop-server) through the [gateway](#gateway), on a listener that reaches no JayPay service.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | `gateway` |
| Kafka | none |
| Other stores | The basket in the memory of the page |
| Configuration | none |

- **Read more**: [frontend/apps/shop/README.md](../frontend/apps/shop/README.md) has the pages and what each does.

## frontend-developers

The developer site, a React app that nginx serves as static files: the documentation a merchant reads to take JayPay payments on its own site. The browser reaches it through the [gateway](#gateway), on a listener that reaches no service at all.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | `gateway` |
| Kafka | none |
| Other stores | none |
| Configuration | none |

- **Read more**: [frontend/apps/developers/README.md](../frontend/apps/developers/README.md) has the pages and what each does.

## gateway

Envoy Gateway, the one entry of the six sites. It holds the route tables, checks the customer token on the customer API, checks the staff token and the role each route of the admin console needs, checks the staff token, the role and the groups each route of the settlement site needs, limits the request rate of the customer API in the cluster, and forwards. Decision [0040](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0040-gateway-api-with-envoy-gateway.md).

| | |
| --- | --- |
| Host port | `8090`, `8091`, `8094`, `8097`, `8098`, `8099` |
| Memory limit | `384m` |
| Database | none |
| Calls | `frontend-web`, `frontend-admin`, `frontend-partner`, `frontend-settlement`, `frontend-shop`, `frontend-developers`, `shop-server`, `membership-service`, `banking-service`, `money-service`, `remittance-service`, `payment-service`, `money-aggregation-service`, `money-query-service`, `event-flow-service`, `wallet-service`, and Keycloak |
| Called by | the browser, and in the cluster Prometheus, which scrapes the rate limit counters of every proxy on port 19001 |
| Kafka | none |
| Other stores | Its own certificates in the volume `gateway-state`, written by `gateway-certificates` before it starts |
| Configuration | `infra/docker/gateway/envoy-gateway.yaml` and the resources in `infra/docker/gateway/config/gateway.yaml`, both copied into the image `jaypay/gateway` |

### What it does

The routes, the rate limits, the staff realm and the roles are values of the chart `deploy/charts/gateway`. `make gateway-config` renders them into `infra/docker/gateway/config/gateway.yaml` for Compose, where Envoy Gateway runs in its standalone mode and reads that file, and Argo CD applies the same chart to the cluster. `make verify` fails when the file and the chart differ. In Compose the gateway starts only after `keycloak-config` applied the realm files to Keycloak and exited, so it never checks a token against a realm that lacks a setting of its file.

On the listener `web`, port 8090:

- A method and path of the table below go to the service, without the `/api/<service>` prefix. A member id is digits only.
- Before it routes a request, the gateway removes the headers `X-JayPay-Member-Id`, `X-JayPay-Staff-Roles`, `X-JayPay-Staff-Groups`, `X-JayPay-Staff-Auth-Time`, `X-JayPay-Service` and `X-JayPay-Staff` that the client sent and sets `X-JayPay-Customer-Site`, on every request of this listener. The client can neither send the member id, a service name or a staff member nor drop the mark.
- The gateway writes the roles and the groups of the token into `X-JayPay-Staff-Roles` and `X-JayPay-Staff-Groups` as a JSON list in Base64, because Envoy encodes a claim that is a list this way. payment-service reads that form, and a list separated by commas, which the tests and a service on the network send.
- Every route of the table except the sign-up and the two of a merchant's server needs an access token of the realm `customer` for the client `jaypay-customer-site`, signed with a key of the realm. The gateway answers 401 `UNAUTHENTICATED` without one and refuses an ID token. It writes the claim `membership_id` of the token into the header `X-JayPay-Member-Id`. A service answers 403 `NOT_YOUR_MEMBERSHIP` to a request with `X-JayPay-Customer-Site` that names another member or carries no member id, so a token without the claim opens nothing. Decisions [0044](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0044-customers-sign-in-through-keycloak.md) and [0045](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0045-customer-requests-marked-by-the-gateway.md).
- `/realms/customer/` and `/resources/` go to Keycloak, which serves the sign-in page, the tokens and the theme. The master and the staff realm have no route on this listener. The client `admin-cli` of the realm gives no token for a password.
- Everything else goes to frontend-web.
- The two routes of `customerSite.merchantRoutes` are for the server of a merchant, not for a screen: `POST /api/payment/checkout/sessions` and `GET /api/payment/checkout/sessions/{sessionId}` on the origin of the customer site. The gateway checks no token on them and passes the header `Authorization: Bearer <key>` to payment-service, which answers 401 `INVALID_API_KEY` itself, so the gateway does not replace a 401 on them. A customer token in that header is no key and gets the same 401. In the cluster one client address may send 120 requests a minute to the two together, counted apart from the limits below.
- A session id in a path is `cs_` and 32 hex digits. Any other id has no route and gets the 404 of the site.
- In the cluster, one client address may send 300 requests a minute to the other routes of the table together, and 30 a minute to the route marked sign-in, which is the sign-up, with or without a query string. The Keycloak route counts 300 a minute of its own. The gateway answers 429 above a limit. The counts live in Valkey, so the limit holds across proxies. A request passes uncounted when the rate limit service or Valkey does not answer, and Prometheus then raises the alert `GatewayRateLimitFailedOpen` until 10 minutes after the last such request. The Compose stack has no rate limit. Decisions [0042](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0042-rate-limits-of-the-customer-api.md) and [0053](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0053-rate-limit-fails-open-in-sight.md).

| Method and path | Limit |
| --- | --- |
| `POST /api/membership/memberships`, without a token | sign-in |
| `GET /api/membership/memberships/{id}` | |
| `GET /api/membership/memberships/{id}/name` | |
| `GET /api/membership/memberships/merchants` | |
| `GET /api/banking/banking/account/{id}` | |
| `POST /api/banking/banking/account/register` | |
| `GET /api/banking/banking/payout-accounts/{id}` | |
| `PUT /api/banking/banking/payout-accounts/{id}` | |
| `POST /api/money/money/member-money` | |
| `POST /api/money/money/increase-eda` | |
| `GET /api/money/money/top-ups/{id}` | |
| `POST /api/remittance/remittance/request` | |
| `GET /api/remittance/remittance/{id}` | |
| `POST /api/payment/payment/request` | |
| `GET /api/payment/payment/history/{id}` | |
| `PUT /api/payment/merchants/{id}/payout-account` | |
| `GET /api/payment/payment/checkout/{sessionId}` | |
| `POST /api/payment/payment/checkout/{sessionId}/approve` | |
| `POST /api/payment/checkout/sessions`, without a token, with an API key | merchant |
| `GET /api/payment/checkout/sessions/{sessionId}`, without a token, with an API key | merchant |

On the listener `admin`, port 8091:

- `/realms/staff/` and `/resources/` go to Keycloak, so the browser signs in on the origin of the console.
- A method and path of the table below go to the service, without the `/api/<service>` prefix, when the request carries a staff token with the role. A valid token is signed by a key of the realm, has the issuer `http://localhost:8091/realms/staff` and the audience `jaypay-admin-console`, and has not expired. The gateway fetches the keys from Keycloak.
- Without a valid token the answer is 401 `UNAUTHENTICATED`, and with a token that lacks the role or names another audience 403 `FORBIDDEN`, both as JSON.
- This listener sets no `X-JayPay-Customer-Site`, so the services answer staff as they answer each other, for any member.
- Before it routes a request, the gateway removes the headers `X-JayPay-Staff`, `X-JayPay-Staff-Roles`, `X-JayPay-Staff-Groups`, `X-JayPay-Staff-Auth-Time` and `X-JayPay-Service` that the client sent, and on a route of the table it writes the claim `preferred_username` of the staff token into `X-JayPay-Staff`, so a service learns who acts and the client cannot name someone else.
- On the steps on the checkpoint of the bank balance, the routes marked `roles: true` in `adminConsole.routes`, it also writes the roles of the token into `X-JayPay-Staff-Roles`, and money-service checks the role again, decision [0189](decisions/archive/0.21.0/0189-the-steps-on-the-checkpoint-of-the-bank-balance-are-granted-by-the-roles-of-the-admin-console.md).
- Everything else goes to frontend-admin.

| Method and path | Role |
| --- | --- |
| `GET /api/membership/memberships` | viewer |
| `GET /api/membership/memberships/{id}` | viewer |
| `PUT /api/membership/memberships/{id}` | operator |
| `GET /api/banking/banking/account/{id}` | viewer |
| `POST /api/money/money/member-money` | viewer |
| `GET /api/money/money/top-ups/{id}` | viewer |
| `GET /api/remittance/remittance/{id}` | viewer |
| `GET /api/payment/payment/history/{id}` | viewer |
| `POST /api/money-aggregation/money/aggregation/get-money-sum-by-address` | viewer |
| `GET /api/money-query/money/query/get-money-sum-by-address/{address}` | viewer |
| `GET /api/money-query/money/query/recharges-waiting-for-address` | viewer |
| `POST /api/money-query/money/query/recharges-waiting-for-address/{messageId}/close` | operator |
| `GET /api/money-query/money/query/parked-records` | viewer |
| `POST /api/money-query/money/query/parked-records/{topic}/{partition}/{offset}/process-again` | operator |
| `POST /api/money-query/money/query/parked-records/{topic}/{partition}/{offset}/close` | operator |
| `GET /api/payment/payment/normal-status` | viewer |
| `GET /api/payment/merchants/{id}` | viewer |
| `PUT /api/payment/merchants/{id}` | operator |
| `GET /api/payment/merchants/{id}/api-keys` | viewer |
| `DELETE /api/payment/merchants/{id}/api-keys/{keyId}` | operator |
| `GET /api/event-flow/flows` | viewer |
| `GET /api/event-flow/flows/{type}/{id}` | viewer |
| `GET /api/event-flow/flows/parked-records` | viewer |
| `POST /api/event-flow/flows/parked-records/{topic}/{partition}/{offset}/process-again` | operator |
| `POST /api/event-flow/flows/parked-records/{topic}/{partition}/{offset}/close` | operator |

The realm roles `viewer`, `operator` and `admin` in `realm_access.roles` are the roles. A route for viewer admits all three, a route for operator admits operator and admin, and a route for admin admits only admin. A disabled account or a removed role stops new sign-ins and refreshes at once, and an access token issued before keeps working until it expires, at most 3 minutes later.

The image `jaypay/gateway` is the Envoy Gateway image with the Envoy binary of the matching release copied in, because the standalone mode would otherwise download Envoy when it starts.

On the listener `partner`, port 8094:

- `/realms/partner/` and `/resources/` go to Keycloak, so the SAML sign-in runs on the origin of the partner site.
- Everything else goes to frontend-partner.
- No JayPay service is reachable, and the gateway checks no token here.

On the listener `settlement`, port 8097:

- `/realms/staff/` and `/resources/` go to Keycloak, so the browser signs in on the origin of the settlement site.
- A method and path of the table below go to payment-service, without the `/api/payment` prefix, when the request carries a staff token of the client `jaypay-settlement-site` whose role and groups open the view of the route. A valid token is signed by a key of the realm `staff`, has the issuer `http://localhost:8091/realms/staff` and the audience `jaypay-settlement-site`, and has not expired, so a token of the admin console answers 401.
- Without a valid token the answer is 401 `UNAUTHENTICATED`, and with a token whose role is below the role of the route or whose groups hold none of the groups of the view 403 `FORBIDDEN`, both as JSON.
- Before it routes a request, the gateway removes the headers `X-JayPay-Staff`, `X-JayPay-Staff-Roles`, `X-JayPay-Staff-Groups`, `X-JayPay-Staff-Auth-Time` and `X-JayPay-Service` that the client sent, and on a route of the table it writes the claim `preferred_username` of the token into `X-JayPay-Staff`, `realm_access.roles` into `X-JayPay-Staff-Roles`, `groups` into `X-JayPay-Staff-Groups` and `auth_time`, the second of the last sign-in as digits, into `X-JayPay-Staff-Auth-Time`. A token without the claim leaves the request without the header. payment-service reads it only to ask for [a fresh sign-in before a raise of a payout limit](api-contract.md#post-settlementpayout-limits).
- payment-service checks the same again on every route under `/settlement/`. It finds the route in its registry, `src/adapter/settlement_site.rs`, and answers 403 `VIEW_NOT_OPEN` when `X-JayPay-Staff` comes with roles below the role of the route or groups outside its view, or when the request carries `X-JayPay-Customer-Site`. A route that is not in the registry answers 403 `VIEW_NOT_REGISTERED`. A request without `X-JayPay-Staff` is a call inside the network and answers 403 `SERVICE_NOT_NAMED` unless it names its service in `X-JayPay-Service`, the rule of [#292](https://github.com/chrysaor/jaypay-rs/issues/292). On Compose that name is a claim and not a proof. On Kubernetes the caller proves it, and `backend/libs/common/callers.json` lists no service as a caller of a settlement route, so only the gateway reaches them, see [Service identity](../SECURITY.md#service-identity).
- Everything else goes to frontend-settlement.

| Method and path | View | Role |
| --- | --- | --- |
| `GET /api/payment/settlement/payouts` | payouts | settlement-operator |
| `GET /api/payment/settlement/unpaid-payments` | unpaid-payments | settlement-operator |
| `POST /api/payment/settlement/unpaid-payments/{id}/settle-again` | unpaid-payments | settlement-manager |
| `GET /api/payment/settlement/merchant-reconciliation` | merchant-reconciliation | settlement-operator |
| `POST /api/payment/settlement/merchant-reconciliation/{id}/reconcile-again` | merchant-reconciliation | settlement-manager |
| `GET /api/payment/settlement/merchant-reconciliation/schedule` | reconciliation-schedule | settlement-viewer |
| `GET /api/payment/settlement/merchant-reconciliation/schedule/changes` | reconciliation-schedule | settlement-viewer |
| `PUT /api/payment/settlement/merchant-reconciliation/schedule` | reconciliation-schedule | settlement-manager |
| `GET /api/payment/settlement/payout-stop` | payout-stop | settlement-viewer |
| `GET /api/payment/settlement/payout-stop/merchants` | payout-stop | settlement-viewer |
| `POST /api/payment/settlement/payout-stop` | payout-stop | settlement-manager |
| `POST /api/payment/settlement/payout-stop/lift` | payout-stop | settlement-manager |
| `GET /api/payment/settlement/payout-limits` | payout-limits | settlement-viewer |
| `GET /api/payment/settlement/payout-limits/changes` | payout-limits | settlement-viewer |
| `POST /api/payment/settlement/payout-limits` | payout-limits | settlement-manager |
| `GET /api/payment/settlement/payout-authority` | payout-stop | settlement-admin |
| `POST /api/payment/settlement/payout-authority/adoption` | payout-stop | settlement-admin |
| `GET /api/payment/settlement/payouts/export`, `unpaid-payments/export`, `merchant-reconciliation/export`, `approvals/export`, `refunds/export`, `negative-balances/export`, `webhook-deliveries/export` | the view of the list | settlement-operator |
| `GET /api/payment/settlement/merchant-reconciliation/schedule/changes/export` | reconciliation-schedule | settlement-viewer |
| `GET /api/payment/settlement/payout-stop/merchants/export` | payout-stop | settlement-viewer |
| `GET /api/payment/settlement/exports`, `GET /api/payment/settlement/exports/export` | exports | settlement-manager |

On the listener `shop`, port 8098, which prod does not have:

- `/api/` goes to shop-server, with the path as it is. At most 60 requests a minute from one address are taken in the cluster, because every new order opens a checkout session at JayPay and nobody signs in to the shop.
- Everything else goes to frontend-shop.
- No JayPay service and no realm of Keycloak is reachable, and the gateway checks no token here. It removes the headers `X-JayPay-Staff`, `X-JayPay-Staff-Roles`, `X-JayPay-Staff-Groups`, `X-JayPay-Staff-Auth-Time` and `X-JayPay-Service` that the client sent.

On the listener `developers`, port 8099:

- Everything goes to frontend-developers. No service and no realm is reachable.

| View | Groups |
| --- | --- |
| payouts | finance, merchant-operations |
| unpaid-payments | finance, merchant-operations |
| merchant-reconciliation | finance, merchant-operations, risk |
| reconciliation-schedule | finance |
| payout-stop | finance, risk |
| payout-limits | finance, risk |
| approvals | finance, merchant-operations, risk |
| refunds | finance, merchant-operations, risk |
| webhook-deliveries | merchant-operations |
| exports | finance, merchant-operations, risk |

The realm roles `settlement-viewer`, `settlement-operator`, `settlement-manager` and `settlement-admin` in `realm_access.roles` are the roles, and the Keycloak groups of the realm `staff` in the claim `groups` are the groups. A route for a role admits that role and each role after it in this order, so a route for settlement-viewer admits all four and a route for settlement-admin only the admin. No screen of the site calls a route for settlement-admin, and no account of the realm holds that role: an admin of the realm gives it to a person who has to read `GET /settlement/payout-authority`. A route opens when the role is admitted and one group of the person is a group of its view. The roles `viewer`, `operator` and `admin` of the admin console open no route here. `settlementSite` of the chart `deploy/charts/gateway` holds the roles, the views and the routes, and `frontend/apps/settlement/src/views.test.ts` fails when the registry of the site and these values differ, as `backend/services/payment-service/tests/settlement_site.rs` fails when the registry of payment-service and these values differ or a route under `/settlement/` is served outside the registry. Decision [0075](decisions/archive/0.15.0/0075-settlement-runs-on-a-site-of-its-own-whose-views-open-by-role-and-group.md).

## traffic-generator

Keeps three members of its own topping up, sending money and paying, so that a stack nobody uses still fills its dashboards, logs, traces and the event flow of the admin console. It runs in Compose and in the environments local and dev, not in prod.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | none |
| Kafka | none |
| Other stores | none |
| Configuration | `TRAFFIC_INTERVAL_SECONDS`, `TRAFFIC_CUSTOMER_SITE_ADDRESS`, `TRAFFIC_ADMIN_CONSOLE_ADDRESS`, `CUSTOMER_SITE_URL`, `ADMIN_CONSOLE_URL`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. Secrets: `TRAFFIC_CUSTOMER_PASSWORD` from `SEED_CUSTOMER_PASSWORD`, `STAFF_OPERATOR_USERNAME`, `STAFF_OPERATOR_PASSWORD`. |

traffic-generator calls no service. It goes through the gateway like a browser: it signs in at Keycloak with the authorization code flow of the customer site and sends the requests of the screens with that token. It posts an account and its password only to the sign-in form of the realm it signs in to, at the gateway it is configured with, and a page whose form names any other address ends the sign-in. The code is in `backend/services/traffic-generator`. It serves nothing on port 8080, and its management port answers the health checks and the metrics of the shared crate.

- **Read more**: [traffic.md](traffic.md) has what it sends, how to change its rate, and `make traffic` with the check of the money.

## shop-server

The server of the demo shop. It stands for the server of a company outside JayPay: it holds the API key of a merchant, opens a checkout session for each order and completes an order only after it read the paid session from JayPay. It runs in Compose and in the environments local and dev, not in prod, and neither does [frontend-shop](#frontend-shop): the owner decided on 2026-12-07 that production runs no demo shop.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | `gateway` |
| Kafka | none |
| Other stores | The newest 500 orders in its memory |
| Configuration | `JAYPAY_API_URL`, `JAYPAY_SITE_URL`, `SHOP_URL`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `SERVICE_IDENTITY`, `RUST_LOG`. Secrets: `JAYPAY_API_KEY` from `SHOP_JAYPAY_API_KEY`. |

shop-server calls no service. It asks `POST /checkout/sessions` and `GET /checkout/sessions/{sessionId}` at the listener of the customer site, `/api/payment/` on port 8090 of the gateway, with `Authorization: Bearer <key>`, which is the only way in that a company outside JayPay has. So it is no caller in `backend/libs/common/callers.json`, no NetworkPolicy lets it reach a service, and in a cluster it runs with `SERVICE_IDENTITY: declared`, because it holds no service token and checks none: its callers are browsers.

[backend/services/shop-server/README.md](../backend/services/shop-server/README.md) has its endpoints, how it decides that an order is paid, and its limits. Decision [0094](decisions/archive/0.15.0/0094-the-demo-shop-runs-as-a-company-outside-jaypay-and-gets-its-key-after-the-stack-started.md).

- **Read more**: [backend/services/shop-server/README.md](../backend/services/shop-server/README.md) has its endpoints, the API key and `make shop-key`.
