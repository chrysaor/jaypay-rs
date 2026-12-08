# Decisions

One file for each decision that shaped the Rust version of JayPay: the situation, the options, the choice, what it cost, and the release it was made for. The code shows what was built. These records say why. The decisions of the Java version up to 0.9.0 are in [its records](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md), and a record here links one of them by its full URL.

## When to write one

Add a record in the PR that makes the decision when any of these is true:

- The PR picks one of two or more options that an issue or a review named.
- It adds a component, a workload, a Kafka topic or a tool, or removes one.
- It changes a rule in `CLAUDE.md`, `CONTRIBUTING.md` or the gate.
- It undoes or replaces an earlier decision. Mark the old record `superseded` and link the new one.

A bug fix that follows the existing design does not need one. Write down only what the issue, the PR or the owner says. When the reason for a choice is not written anywhere, ask before you record it.

## Format

Name the file `NNNN-short-name.md` with the next free number, and add it to the index below. Use these sections, in this order:

| Section | What it says |
| --- | --- |
| Release | The release the decision went into, as `X.Y.Z`. A decision on `develop` that is not released yet is `X.Y.Z` with the next milestone |
| Status | `accepted`, `superseded by NNNN`, or `open` |
| Context | The situation and the problem, with the evidence |
| Options | The options that were on the table. Say so when only one was recorded |
| Decision | What was chosen and how it works now |
| What we gave up | The costs, limits and leftovers the choice accepted |
| When to decide again | The event or the open issue that would reopen it |
| Links | The issues and PRs |

Keep it to one page. Leave out secrets, account values and request examples that would work as an attack.

## Index

| # | Decision | Release | Status | Evidence |
| --- | --- | --- | --- | --- |
| [0001](0001-management-contract-and-metrics-of-the-java-images.md) | A Rust service serves the management port, the health paths and the HTTP metrics of the Java images | 0.10.0 | superseded by 0020 | [#1](https://github.com/chrysaor/jaypay-rs/issues/1) |
| [0002](0002-one-dockerfile-for-every-rust-service.md) | One Dockerfile builds every Rust service as a static binary on distroless, without BuildKit | 0.10.0 | accepted | [#1](https://github.com/chrysaor/jaypay-rs/issues/1) |
| [0003](0003-logs-on-stdout-traces-over-otlp.md) | A Rust service writes its logs to stdout as JSON lines and sends its traces over OTLP | 0.10.0 | accepted | [#1](https://github.com/chrysaor/jaypay-rs/issues/1), [chrysaor/JayPay#358](https://github.com/chrysaor/JayPay/issues/358) |
| [0004](0004-collector-reads-the-stdout-of-rust-services.md) | The Collector reads the stdout of the Rust services from the container log files | 0.10.0 | accepted | [#9](https://github.com/chrysaor/jaypay-rs/issues/9), [chrysaor/JayPay#358](https://github.com/chrysaor/JayPay/issues/358) |
| [0005](0005-postgres-through-sqlx-with-migrations-applied-at-start.md) | A Rust service reaches PostgreSQL through sqlx and applies its embedded migrations when it starts | 0.10.0 | accepted | [#10](https://github.com/chrysaor/jaypay-rs/issues/10) |
| [0006](0006-kafka-consumer-on-rskafka-with-offsets-in-postgres.md) | A Rust service reads Kafka through rskafka and keeps its offsets in its own PostgreSQL database | 0.10.0 | accepted | [#15](https://github.com/chrysaor/jaypay-rs/issues/15) |
| [0007](0007-payment-service-leaves-a-flyway-baseline-at-version-4.md) | payment-service leaves a Flyway baseline at version 4 for the Java image | 0.10.0 | accepted | [#40](https://github.com/chrysaor/jaypay-rs/issues/40) |
| [0008](0008-durably-crates-start-in-jaypay-rs.md) | The durably crates for an outbox, an inbox, deadlines and sagas start in the backend workspace of jaypay-rs | 0.10.0 | accepted | [#2](https://github.com/chrysaor/jaypay-rs/issues/2) |
| [0009](0009-membership-service-seals-emails-with-aes-gcm.md) | membership-service seals emails with the aes-gcm crate | 0.10.0 | accepted | [#49](https://github.com/chrysaor/jaypay-rs/issues/49) |
| [0010](0010-saga-steps-call-other-services-over-http.md) | The steps of a saga call other services over HTTP instead of sending commands over Kafka | 0.10.0 | accepted | [#51](https://github.com/chrysaor/jaypay-rs/issues/51) |
| [0011](0011-money-service-leaves-a-flyway-baseline-at-version-3.md) | money-service leaves a Flyway baseline at version 3 for the Java image | 0.10.0 | accepted | [#53](https://github.com/chrysaor/jaypay-rs/issues/53) |
| [0012](0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md) | money-service runs the top-up saga on the durably crates, in tables of a new migration that keep the sagas that ended | 0.10.0 | superseded by 0061 for the attempts of a deadline | [#53](https://github.com/chrysaor/jaypay-rs/issues/53) |
| [0013](0013-a-credited-top-up-goes-to-kafka-through-the-outbox.md) | A credited top-up goes to the Kafka topic `jaypay.wallet.recharged` through the outbox, at least once | 0.10.0 | accepted | [#53](https://github.com/chrysaor/jaypay-rs/issues/53) |
| [0014](0014-money-query-service-counts-region-totals-in-postgres-from-zero.md) | money-query-service counts the region totals in PostgreSQL from zero, once per message through `durably_inbox` | 0.10.0 | accepted | [#55](https://github.com/chrysaor/jaypay-rs/issues/55) |
| [0015](0015-the-stack-runs-every-service-from-the-rust-images.md) | The stack runs every service from the Rust images, without Axon Server or DynamoDB Local | 0.10.0 | accepted | [#59](https://github.com/chrysaor/jaypay-rs/issues/59) |
| [0016](0016-the-local-cluster-runs-on-kind.md) | The local cluster runs on kind instead of minikube | 0.10.0 | accepted | [#57](https://github.com/chrysaor/jaypay-rs/issues/57) |
| [0017](0017-durably-crates-under-mit-or-apache-2.md) | The durably crates are licensed under MIT or Apache-2.0, with both texts in each crate | 0.10.0 | accepted | [#74](https://github.com/chrysaor/jaypay-rs/issues/74) |
| [0018](0018-rust-images-are-published-as-jaypay-rs.md) | The Rust images are published as jaypay-rs-<name>, and the Java images keep jaypay-<name> | 0.10.0 | accepted | [#79](https://github.com/chrysaor/jaypay-rs/issues/79) |
| [0019](0019-a-service-runs-only-the-image-this-repository-builds.md) | A service runs only the image this repository builds | 0.11.0 | accepted | [#66](https://github.com/chrysaor/jaypay-rs/issues/66) |
| [0020](0020-the-management-port-answers-health-and-metrics.md) | The management port answers /health and /metrics, and the pool gauges are db_pool_connections | 0.11.0 | accepted | [#90](https://github.com/chrysaor/jaypay-rs/issues/90) |
| [0021](0021-cargo-deny-checks-the-rust-dependencies.md) | cargo-deny checks the Rust dependencies in make verify | 0.11.0 | accepted | [#98](https://github.com/chrysaor/jaypay-rs/issues/98) |
| [0022](0022-ended-sagas-and-handled-messages-are-kept-30-days.md) | Ended sagas and handled messages are kept 30 days | 0.11.0 | accepted | [#68](https://github.com/chrysaor/jaypay-rs/issues/68) |
| [0023](0023-0-11-0-drops-what-only-the-java-version-read.md) | 0.11.0 drops what only the Java version read | 0.11.0 | accepted | [#67](https://github.com/chrysaor/jaypay-rs/issues/67) |
| [0024](0024-the-collector-keeps-its-place-in-a-volume-in-compose.md) | The Collector keeps its place in a volume in Compose | 0.11.0 | accepted | [#72](https://github.com/chrysaor/jaypay-rs/issues/72) |
| [0025](0025-a-service-waits-30-seconds-for-its-database-at-the-start.md) | A service waits 30 seconds for its database at the start | 0.12.0 | superseded by 0039 | [#106](https://github.com/chrysaor/jaypay-rs/issues/106) |
| [0026](0026-readiness-follows-postgresql-and-liveness-does-not.md) | Readiness follows PostgreSQL and liveness does not | 0.12.0 | accepted | [#73](https://github.com/chrysaor/jaypay-rs/issues/73) |
| [0027](0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md) | Terraform state lives in S3, and the environments in their own repository | 0.12.0 | accepted | [#82](https://github.com/chrysaor/jaypay-rs/issues/82) |
| [0028](0028-the-staff-makes-a-member-corporate.md) | The staff makes a member corporate | 0.12.0 | accepted | [#125](https://github.com/chrysaor/jaypay-rs/issues/125) |
| [0029](0029-membership-service-waits-30-seconds-for-the-key-in-vault.md) | membership-service waits 30 seconds for the key in Vault | 0.12.0 | superseded by 0039 | [#126](https://github.com/chrysaor/jaypay-rs/issues/126) |
| [0030](0030-time-replaces-chrono-in-our-code-and-rskafka-keeps-it.md) | time replaces chrono in our code, and rskafka keeps it | 0.12.0 | accepted | [#101](https://github.com/chrysaor/jaypay-rs/issues/101) |
| [0031](0031-a-traffic-generator-runs-in-every-environment-but-production.md) | A traffic generator runs in every environment but production | 0.12.0 | accepted | [#117](https://github.com/chrysaor/jaypay-rs/issues/117) |
| [0032](0032-the-collector-collects-the-logs-of-the-dependency-components.md) | The Collector collects the logs of the dependency components | 0.12.0 | accepted | [#141](https://github.com/chrysaor/jaypay-rs/issues/141) |
| [0033](0033-every-environment-logs-at-info.md) | Every environment logs at INFO, and one service is lowered through its values | 0.12.0 | accepted | [#143](https://github.com/chrysaor/jaypay-rs/issues/143) |
| [0034](0034-state-is-event-sourced-on-a-store-of-our-own.md) | State is event sourced, on an event store of our own in PostgreSQL | 0.13.0 | accepted | [#157](https://github.com/chrysaor/jaypay-rs/issues/157) |
| [0035](0035-a-wallet-records-an-event-for-each-reason-its-balance-changes.md) | A wallet records an event for each reason its balance changes | 0.13.0 | accepted | [#158](https://github.com/chrysaor/jaypay-rs/issues/158) |
| [0036](0036-the-databases-on-aws-run-on-aurora-serverless-v2-and-everything-runs-postgresql-18.md) | The databases on AWS run on Aurora Serverless v2, and everything runs PostgreSQL 18 | 0.13.0 | accepted | [#165](https://github.com/chrysaor/jaypay-rs/issues/165) |
| [0037](0037-a-service-connects-to-a-database-outside-the-cluster-over-verified-tls.md) | A service connects to a database outside the cluster over verified TLS | 0.13.0 | accepted | [#171](https://github.com/chrysaor/jaypay-rs/issues/171) |
| [0038](0038-github-actions-applies-terraform-with-short-lived-credentials-after-an-approval.md) | GitHub Actions applies Terraform with short-lived credentials, after an approval | 0.13.0 | accepted | [#173](https://github.com/chrysaor/jaypay-rs/issues/173) |
| [0039](0039-a-service-waits-120-seconds-for-its-database-and-for-vault.md) | A service waits 120 seconds for its database and for Vault at the start | 0.14.0 | accepted | [#183](https://github.com/chrysaor/jaypay-rs/issues/183) |
| [0040](0040-external-secrets-operator-fills-the-secrets-of-a-cluster-on-aws-from-secrets-manager.md) | External Secrets Operator fills the Secrets of a cluster on AWS from Secrets Manager | 0.14.0 | accepted | [#166](https://github.com/chrysaor/jaypay-rs/issues/166) |
| [0041](0041-terraform-owns-the-load-balancer-and-the-dns-records-of-the-sites.md) | Terraform owns the load balancer and the DNS records of the sites | 0.14.0 | accepted | [#188](https://github.com/chrysaor/jaypay-rs/issues/188) |
| [0042](0042-a-terraform-repository-holds-the-environments-and-a-copy-of-the-modules.md) | A Terraform repository holds the environments and a copy of the modules | 0.14.0 | superseded by 0047 for the copy | [#193](https://github.com/chrysaor/jaypay-rs/issues/193) |
| [0043](0043-the-environments-are-local-dev-staging-and-prod.md) | The environments are local, dev, staging and prod, and the one on AWS is dev | 0.14.0 | accepted | [#199](https://github.com/chrysaor/jaypay-rs/issues/199) |
| [0044](0044-a-merchant-takes-a-payment-through-a-checkout-session.md) | A merchant takes a payment through a checkout session, an API key and a redirect to JayPay | 0.14.0 | accepted | [#201](https://github.com/chrysaor/jaypay-rs/issues/201) |
| [0045](0045-a-release-candidate-publishes-its-charts-by-version.md) | A release candidate publishes its charts by version | 0.14.0 | accepted | [#194](https://github.com/chrysaor/jaypay-rs/issues/194) |
| [0046](0046-which-trivy-alerts-on-the-terraform-modules-are-fixed-and-which-stay.md) | Which Trivy alerts on the Terraform modules are fixed and which stay | 0.13.0 | accepted | [#217](https://github.com/chrysaor/jaypay-rs/issues/217) |
| [0047](0047-the-terraform-repository-reads-the-modules-by-version.md) | The Terraform repository reads the modules by version, not from a copy | 0.14.0 | accepted | [#223](https://github.com/chrysaor/jaypay-rs/issues/223) |
| [0048](0048-a-recharge-with-an-unconfirmed-rollback-is-asked-again-and-held-in-suspense.md) | A recharge with an unconfirmed rollback is asked again at the bank and held in suspense | 0.14.0 | accepted | [#207](https://github.com/chrysaor/jaypay-rs/issues/207) |
| [0049](0049-an-operator-settles-a-recharge-that-needs-review-with-a-reason-and-an-audit-row.md) | An operator settles a recharge that needs review, with a reason and an audit row | 0.14.0 | accepted | [#208](https://github.com/chrysaor/jaypay-rs/issues/208) |
| [0050](0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md) | A remittance the sweep gave up on is refunded by hand, with a coded reason and a kept audit row | 0.14.0 | accepted | [#208](https://github.com/chrysaor/jaypay-rs/issues/208) |
| [0051](0051-a-payment-the-sweep-gave-up-on-is-only-tried-again-by-hand.md) | A payment the sweep gave up on is only tried again by hand | 0.14.0 | accepted | [#208](https://github.com/chrysaor/jaypay-rs/issues/208) |
| [0052](0052-an-action-on-a-recharge-in-review-carries-a-reason-code-and-its-audit-row-is-kept.md) | An action on a recharge in review carries a reason code, and its audit row is kept | 0.14.0 | accepted | [#208](https://github.com/chrysaor/jaypay-rs/issues/208) |
| [0053](0053-a-lease-on-the-row-lets-one-request-send-a-transfer.md) | A lease on the row lets one request send a transfer to the bank | 0.14.0 | accepted | [#244](https://github.com/chrysaor/jaypay-rs/issues/244) |
| [0058](0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md) | A paid payment that is not paid out is listed with its reason, and a payout is only asked again | 0.14.0 | superseded by 0067 | [#266](https://github.com/chrysaor/jaypay-rs/issues/266) |
| [0063](0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md) | A payout whose payment debit the ledger does not hold is refused, not filled in | 0.14.0 | accepted | [#284](https://github.com/chrysaor/jaypay-rs/issues/284) |
| [0064](0064-a-merchant-reads-its-own-payments-and-payouts-with-its-api-key-or-as-the-signed-in-member.md) | A merchant reads its own payments and payouts, with its API key or as the signed-in member | 0.14.0 | accepted | [#281](https://github.com/chrysaor/jaypay-rs/issues/281), [#282](https://github.com/chrysaor/jaypay-rs/issues/282) |
| [0068](0068-the-payments-of-each-merchant-are-reconciled-against-the-ledger-and-the-payouts.md) | The payments of each merchant are reconciled against the ledger and the payouts, and a mismatch holds the payouts of that merchant | 0.14.0 | accepted | [#283](https://github.com/chrysaor/jaypay-rs/issues/283) |
| [0066](0066-every-change-of-the-terms-of-a-merchant-is-recorded-with-its-reason.md) | Every change of the terms of a merchant is recorded with its reason | 0.14.0 | accepted | [#287](https://github.com/chrysaor/jaypay-rs/issues/287) |
| [0069](0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md) | Who changed a member, an API key or a bank account is recorded | 0.14.0 | accepted | [#292](https://github.com/chrysaor/jaypay-rs/issues/292) |
| [0059](0059-a-worker-outlives-a-panic-and-counts-it.md) | A worker outlives a panic and counts it | 0.14.0 | accepted | [#271](https://github.com/chrysaor/jaypay-rs/issues/271) |
| [0061](0061-a-deadline-of-a-top-up-fails-after-ten-attempts-and-a-person-acts-on-late-work.md) | A deadline of a top-up fails after 10 attempts, and a person runs it again or cancels a call | 0.14.0 | accepted | [#262](https://github.com/chrysaor/jaypay-rs/issues/262), [#272](https://github.com/chrysaor/jaypay-rs/issues/272) |
| [0054](0054-a-merchant-fee-rate-is-at-most-ten-percent.md) | A merchant's fee rate is at most ten percent | 0.14.0 | accepted | [#254](https://github.com/chrysaor/jaypay-rs/issues/254) |
| [0055](0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md) | A refund by hand voids the credit or the transfer first | 0.14.0 | accepted | [#256](https://github.com/chrysaor/jaypay-rs/issues/256) |
| [0060](0060-the-bank-gets-30-seconds-and-a-transfer-outlives-its-caller.md) | The bank gets 30 seconds, and a transfer outlives its caller | 0.14.0 | accepted | [#274](https://github.com/chrysaor/jaypay-rs/issues/274) |
| [0062](0062-banking-service-asks-the-bank-about-a-transfer-without-sending-it.md) | banking-service asks the bank about a transfer without sending it | 0.14.0 | accepted | [#278](https://github.com/chrysaor/jaypay-rs/issues/278) |
| [0065](0065-a-remittance-asks-the-bank-about-its-transfer-before-it-sends-or-refunds.md) | A remittance asks the bank about its transfer before it sends or refunds | 0.14.0 | accepted | [#280](https://github.com/chrysaor/jaypay-rs/issues/280) |
| [0071](0071-a-person-closes-a-remittance-the-bank-does-not-settle-with-evidence.md) | A person closes a remittance the bank does not settle, with evidence | 0.14.0 | accepted | [#298](https://github.com/chrysaor/jaypay-rs/issues/298) |
| [0067](0067-every-situation-of-a-payout-has-a-state-and-its-handling.md) | Every situation of a payout has a state and its handling | 0.14.0 | accepted | [#279](https://github.com/chrysaor/jaypay-rs/issues/279) |
| [0056](0056-a-top-up-looks-the-registered-account-up-before-it-opens-its-transaction.md) | A top-up looks the registered account up before it opens its transaction | 0.14.0 | accepted | [#210](https://github.com/chrysaor/jaypay-rs/issues/210) |
| [0070](0070-a-paid-payment-is-refunded-in-full-or-in-part-until-its-payout-starts.md) | A paid payment is refunded in full or in part until its payout starts, one ledger entry for each refund | 0.15.0 | accepted | [#293](https://github.com/chrysaor/jaypay-rs/issues/293) |
| [0072](0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md) | A refund after the payout is owed by the merchant and kept back from its next payouts, which stop while it owes more than they are worth | 0.15.0 | accepted | [#294](https://github.com/chrysaor/jaypay-rs/issues/294) |
| [0073](0073-refunds-are-controlled-for-each-merchant-and-over-the-limit-of-a-day-wait-for-another-operator.md) | Refunds are controlled for each merchant, and those over the limit of a day wait for another operator | 0.15.0 | accepted | [#295](https://github.com/chrysaor/jaypay-rs/issues/295) |
| [0074](0074-a-merchant-is-told-about-its-refunds-by-a-signed-webhook-sent-at-least-once-from-the-outbox.md) | A merchant is told about its refunds by a signed webhook sent at least once from the outbox | 0.15.0 | accepted | [#296](https://github.com/chrysaor/jaypay-rs/issues/296) |
| [0075](0075-settlement-runs-on-a-site-of-its-own-whose-views-open-by-role-and-group.md) | Settlement runs on a site of its own, whose views open by role and group | 0.15.0 | accepted | [#35](https://github.com/chrysaor/jaypay-rs/issues/35) |
| [0076](0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md) | A service proves its name with a Kubernetes service account token | 0.15.0 | accepted | [#305](https://github.com/chrysaor/jaypay-rs/issues/305) |
| [0077](0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md) | Actions on money without the bank wait for approval by amount, counted per staff member and day across the services | 0.15.0 | accepted | [#34](https://github.com/chrysaor/jaypay-rs/issues/34) |
| [0078](0078-the-merchant-console-reads-its-statistics-from-the-query-of-its-summary.md) | The merchant console reads its statistics from the query of its summary, by day, week or month in the time zone of the browser | 0.15.0 | accepted | [#285](https://github.com/chrysaor/jaypay-rs/issues/285) |
| [0085](0085-a-saga-drops-a-repeated-message-id-for-its-kind.md) | A saga drops a repeated message id for its kind, not for its instance | 0.15.0 | accepted | [#273](https://github.com/chrysaor/jaypay-rs/issues/273) |
| [0079](0079-banking-service-reconciles-each-day-with-the-statement-of-the-bank.md) | banking-service reconciles each day with the statement of the bank | 0.15.0 | accepted | [#33](https://github.com/chrysaor/jaypay-rs/issues/33) |
| [0080](0080-money-service-compares-the-bank-account-of-the-ledger-with-the-balance-of-the-bank.md) | money-service compares the BANK account of the ledger with the balance of the bank | 0.15.0 | accepted | [#33](https://github.com/chrysaor/jaypay-rs/issues/33) |
| [0081](0081-alerts-reach-slack-and-discord-through-alertmanager-by-severity.md) | Alerts reach Slack and Discord through Alertmanager, by severity | 0.15.0 | accepted | [#27](https://github.com/chrysaor/jaypay-rs/issues/27), [#28](https://github.com/chrysaor/jaypay-rs/issues/28) |
| [0083](0083-grafana-runs-an-image-that-holds-its-plugin.md) | Grafana runs an image that holds its plugin | 0.15.0 | accepted | [#185](https://github.com/chrysaor/jaypay-rs/issues/185) |
| [0084](0084-the-stacks-scan-the-third-party-images-they-run.md) | The stacks scan the third-party images they run, and a HIGH or CRITICAL finding fails unless an exception that expires accepts it | 0.15.0 | accepted | [#21](https://github.com/chrysaor/jaypay-rs/issues/21) |
| [0086](0086-durably-is-one-crate-in-its-own-repository.md) | durably is one crate in its own repository, and the services take it from crates.io | 0.15.0 | accepted | [#308](https://github.com/chrysaor/jaypay-rs/issues/308) |
| [0087](0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) | money-service becomes the ledger, the top-up flow leaves it, and the journal is the authority | 0.16.0 (unreleased) | accepted | [#291](https://github.com/chrysaor/jaypay-rs/issues/291) |
| [0088](0088-the-reports-of-the-settlement-site-read-copies-that-a-clickhouse-of-their-own-makes-from-postgresql.md) | The reports of the settlement site read copies that a ClickHouse of their own makes from PostgreSQL | 0.15.0 | accepted | [#36](https://github.com/chrysaor/jaypay-rs/issues/36) |
| [0089](0089-a-list-of-the-settlement-site-is-exported-by-the-role-that-reads-it-and-every-export-is-recorded.md) | A list of the settlement site is exported by the role that reads it, and every export is recorded | 0.15.0 | accepted | [#37](https://github.com/chrysaor/jaypay-rs/issues/37) |
| [0090](0090-a-refund-the-ledger-refuses-is-named-and-closed-by-a-person-with-evidence.md) | A refund the ledger refuses is named, and closed by a person with evidence | 0.15.0 | accepted | [#264](https://github.com/chrysaor/jaypay-rs/issues/264) |
| [0091](0091-a-payment-in-review-is-closed-by-voiding-its-debit-first.md) | A payment in review is closed by voiding its debit first | 0.15.0 | accepted | [#265](https://github.com/chrysaor/jaypay-rs/issues/265) |
| [0092](0092-a-payment-stores-the-order-id-of-its-merchant-and-an-order-is-paid-once.md) | A payment stores the order id of its merchant, and an order is paid once | 0.15.0 | accepted | [#290](https://github.com/chrysaor/jaypay-rs/issues/290) |
| [0093](0093-the-developer-site-only-explains-and-keys-and-payments-stay-in-the-merchant-console.md) | The developer site only explains, and keys and payments stay in the merchant console | 0.15.0 | accepted | [#201](https://github.com/chrysaor/jaypay-rs/issues/201) |
| [0094](0094-the-demo-shop-runs-as-a-company-outside-jaypay-and-gets-its-key-after-the-stack-started.md) | The demo shop runs as a company outside JayPay and gets its key after the stack started | 0.15.0 | accepted | [#201](https://github.com/chrysaor/jaypay-rs/issues/201) |
| [0095](0095-where-the-sdk-is-published-and-how-its-versions-and-the-versions-of-the-api-are-named.md) | Where the SDK is published, and how its versions and the versions of the API are named | 0.15.0 | accepted | [#201](https://github.com/chrysaor/jaypay-rs/issues/201) |
| [0096](0096-the-collector-waits-for-clickhouse-before-it-starts.md) | The Collector waits for ClickHouse before it starts | 0.15.0 | accepted | [#367](https://github.com/chrysaor/jaypay-rs/issues/367) |
| [0097](0097-the-api-server-checks-every-pod-of-an-environment-against-three-rules.md) | The API server checks every pod of an environment against three rules, and warns before it refuses | 0.15.0 | accepted | [#338](https://github.com/chrysaor/jaypay-rs/issues/338) |
| [0098](0098-a-pool-of-ten-connections-per-service-and-a-wait-of-three-seconds.md) | A pool of ten connections per service, and a wait of three seconds for one | 0.15.0 | accepted | [#349](https://github.com/chrysaor/jaypay-rs/issues/349) |
| [0099](0099-a-request-body-is-read-into-a-struct-in-its-own-json-types.md) | A request body is read into a struct, each field in its own JSON type | 0.15.0 | accepted | [#350](https://github.com/chrysaor/jaypay-rs/issues/350) |
| [0100](0100-a-wait-of-one-second-for-a-lock-and-ten-for-an-idle-transaction.md) | A wait of one second for a lock, and ten for a transaction that stays idle | 0.15.0 | accepted | [#348](https://github.com/chrysaor/jaypay-rs/issues/348) |
| [0102](0102-a-nat-gateway-in-each-zone.md) | A NAT gateway in each zone | 0.16.0 (unreleased) | accepted | [#411](https://github.com/chrysaor/jaypay-rs/issues/411) |
| [0103](0103-terraform-docs-writes-the-inputs-and-outputs-of-each-module.md) | terraform-docs writes the inputs and outputs of each module, and the gate fails for a missing description | 0.16.0 (unreleased) | accepted | [#408](https://github.com/chrysaor/jaypay-rs/issues/408) |
