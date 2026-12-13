# Decisions

One file for each decision that shaped the Rust version of JayPay: the situation, the options, the choice, what it cost, and the release it was made for. The code shows what was built. These records say why. The decisions of the Java version up to 0.9.0 are in [its records](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md), and a record here links one of them by its full URL.

## Archive

This folder holds the recent records. Once it holds more than 100, the PR that adds the next one moves the 50 oldest to `archive/NNNN-MMMM/`, named after the first and the last number it holds, with a `README.md` that carries their rows of the index. A moved record keeps its number, its name and its text, and every link to it in the repository changes to the new path in the same PR.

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

This table holds the recent records. The older ones are in [archive/0001-0050](archive/0001-0050/README.md).

| # | Decision | Release | Status | Evidence |
| --- | --- | --- | --- | --- |
| [0051](0051-a-payment-the-sweep-gave-up-on-is-only-tried-again-by-hand.md) | A payment the sweep gave up on is only tried again by hand | 0.14.0 | accepted | [#208](https://github.com/chrysaor/jaypay-rs/issues/208) |
| [0052](0052-an-action-on-a-recharge-in-review-carries-a-reason-code-and-its-audit-row-is-kept.md) | An action on a recharge in review carries a reason code, and its audit row is kept | 0.14.0 | accepted | [#208](https://github.com/chrysaor/jaypay-rs/issues/208) |
| [0053](0053-a-lease-on-the-row-lets-one-request-send-a-transfer.md) | A lease on the row lets one request send a transfer to the bank | 0.14.0 | accepted | [#244](https://github.com/chrysaor/jaypay-rs/issues/244) |
| [0054](0054-a-merchant-fee-rate-is-at-most-ten-percent.md) | A merchant's fee rate is at most ten percent | 0.14.0 | accepted | [#254](https://github.com/chrysaor/jaypay-rs/issues/254) |
| [0055](0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md) | A refund by hand voids the credit or the transfer first | 0.14.0 | accepted | [#256](https://github.com/chrysaor/jaypay-rs/issues/256) |
| [0056](0056-a-top-up-looks-the-registered-account-up-before-it-opens-its-transaction.md) | A top-up looks the registered account up before it opens its transaction | 0.14.0 | accepted | [#210](https://github.com/chrysaor/jaypay-rs/issues/210) |
| [0058](0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md) | A paid payment that is not paid out is listed with its reason, and a payout is only asked again | 0.14.0 | superseded by 0067 | [#266](https://github.com/chrysaor/jaypay-rs/issues/266) |
| [0059](0059-a-worker-outlives-a-panic-and-counts-it.md) | A worker outlives a panic and counts it | 0.14.0 | accepted | [#271](https://github.com/chrysaor/jaypay-rs/issues/271) |
| [0060](0060-the-bank-gets-30-seconds-and-a-transfer-outlives-its-caller.md) | The bank gets 30 seconds, and a transfer outlives its caller | 0.14.0 | accepted | [#274](https://github.com/chrysaor/jaypay-rs/issues/274) |
| [0061](0061-a-deadline-of-a-top-up-fails-after-ten-attempts-and-a-person-acts-on-late-work.md) | A deadline of a top-up fails after 10 attempts, and a person runs it again or cancels a call | 0.14.0 | accepted | [#262](https://github.com/chrysaor/jaypay-rs/issues/262), [#272](https://github.com/chrysaor/jaypay-rs/issues/272) |
| [0062](0062-banking-service-asks-the-bank-about-a-transfer-without-sending-it.md) | banking-service asks the bank about a transfer without sending it | 0.14.0 | accepted | [#278](https://github.com/chrysaor/jaypay-rs/issues/278) |
| [0063](0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md) | A payout whose payment debit the ledger does not hold is refused, not filled in | 0.14.0 | accepted | [#284](https://github.com/chrysaor/jaypay-rs/issues/284) |
| [0064](0064-a-merchant-reads-its-own-payments-and-payouts-with-its-api-key-or-as-the-signed-in-member.md) | A merchant reads its own payments and payouts, with its API key or as the signed-in member | 0.14.0 | accepted | [#281](https://github.com/chrysaor/jaypay-rs/issues/281), [#282](https://github.com/chrysaor/jaypay-rs/issues/282) |
| [0065](0065-a-remittance-asks-the-bank-about-its-transfer-before-it-sends-or-refunds.md) | A remittance asks the bank about its transfer before it sends or refunds | 0.14.0 | accepted | [#280](https://github.com/chrysaor/jaypay-rs/issues/280) |
| [0066](0066-every-change-of-the-terms-of-a-merchant-is-recorded-with-its-reason.md) | Every change of the terms of a merchant is recorded with its reason | 0.14.0 | accepted | [#287](https://github.com/chrysaor/jaypay-rs/issues/287) |
| [0067](0067-every-situation-of-a-payout-has-a-state-and-its-handling.md) | Every situation of a payout has a state and its handling | 0.14.0 | accepted | [#279](https://github.com/chrysaor/jaypay-rs/issues/279) |
| [0068](0068-the-payments-of-each-merchant-are-reconciled-against-the-ledger-and-the-payouts.md) | The payments of each merchant are reconciled against the ledger and the payouts, and a mismatch holds the payouts of that merchant | 0.14.0 | accepted | [#283](https://github.com/chrysaor/jaypay-rs/issues/283) |
| [0069](0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md) | Who changed a member, an API key or a bank account is recorded | 0.14.0 | accepted | [#292](https://github.com/chrysaor/jaypay-rs/issues/292) |
| [0070](0070-a-paid-payment-is-refunded-in-full-or-in-part-until-its-payout-starts.md) | A paid payment is refunded in full or in part until its payout starts, one ledger entry for each refund | 0.15.0 | accepted | [#293](https://github.com/chrysaor/jaypay-rs/issues/293) |
| [0071](0071-a-person-closes-a-remittance-the-bank-does-not-settle-with-evidence.md) | A person closes a remittance the bank does not settle, with evidence | 0.14.0 | accepted | [#298](https://github.com/chrysaor/jaypay-rs/issues/298) |
| [0072](0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md) | A refund after the payout is owed by the merchant and kept back from its next payouts, which stop while it owes more than they are worth | 0.15.0 | accepted | [#294](https://github.com/chrysaor/jaypay-rs/issues/294) |
| [0073](0073-refunds-are-controlled-for-each-merchant-and-over-the-limit-of-a-day-wait-for-another-operator.md) | Refunds are controlled for each merchant, and those over the limit of a day wait for another operator | 0.15.0 | accepted | [#295](https://github.com/chrysaor/jaypay-rs/issues/295) |
| [0074](0074-a-merchant-is-told-about-its-refunds-by-a-signed-webhook-sent-at-least-once-from-the-outbox.md) | A merchant is told about its refunds by a signed webhook sent at least once from the outbox | 0.15.0 | accepted | [#296](https://github.com/chrysaor/jaypay-rs/issues/296) |
| [0075](0075-settlement-runs-on-a-site-of-its-own-whose-views-open-by-role-and-group.md) | Settlement runs on a site of its own, whose views open by role and group | 0.15.0 | accepted | [#35](https://github.com/chrysaor/jaypay-rs/issues/35) |
| [0076](0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md) | A service proves its name with a Kubernetes service account token | 0.15.0 | accepted | [#305](https://github.com/chrysaor/jaypay-rs/issues/305) |
| [0077](0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md) | Actions on money without the bank wait for approval by amount, counted per staff member and day across the services | 0.15.0 | accepted | [#34](https://github.com/chrysaor/jaypay-rs/issues/34) |
| [0078](0078-the-merchant-console-reads-its-statistics-from-the-query-of-its-summary.md) | The merchant console reads its statistics from the query of its summary, by day, week or month in the time zone of the browser | 0.15.0 | accepted | [#285](https://github.com/chrysaor/jaypay-rs/issues/285) |
| [0079](0079-banking-service-reconciles-each-day-with-the-statement-of-the-bank.md) | banking-service reconciles each day with the statement of the bank | 0.15.0 | accepted | [#33](https://github.com/chrysaor/jaypay-rs/issues/33) |
| [0080](0080-money-service-compares-the-bank-account-of-the-ledger-with-the-balance-of-the-bank.md) | money-service compares the BANK account of the ledger with the balance of the bank | 0.15.0 | accepted | [#33](https://github.com/chrysaor/jaypay-rs/issues/33) |
| [0081](0081-alerts-reach-slack-and-discord-through-alertmanager-by-severity.md) | Alerts reach Slack and Discord through Alertmanager, by severity | 0.15.0 | accepted | [#27](https://github.com/chrysaor/jaypay-rs/issues/27), [#28](https://github.com/chrysaor/jaypay-rs/issues/28) |
| [0083](0083-grafana-runs-an-image-that-holds-its-plugin.md) | Grafana runs an image that holds its plugin | 0.15.0 | accepted | [#185](https://github.com/chrysaor/jaypay-rs/issues/185) |
| [0084](0084-the-stacks-scan-the-third-party-images-they-run.md) | The stacks scan the third-party images they run, and a HIGH or CRITICAL finding fails unless an exception that expires accepts it | 0.15.0 | accepted | [#21](https://github.com/chrysaor/jaypay-rs/issues/21) |
| [0085](0085-a-saga-drops-a-repeated-message-id-for-its-kind.md) | A saga drops a repeated message id for its kind, not for its instance | 0.15.0 | accepted | [#273](https://github.com/chrysaor/jaypay-rs/issues/273) |
| [0086](0086-durably-is-one-crate-in-its-own-repository.md) | durably is one crate in its own repository, and the services take it from crates.io | 0.15.0 | accepted | [#308](https://github.com/chrysaor/jaypay-rs/issues/308) |
| [0087](0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) | money-service becomes the ledger, the top-up flow leaves it, and the journal is the authority | 0.16.0 | accepted | [#291](https://github.com/chrysaor/jaypay-rs/issues/291) |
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
| [0101](0101-tls-runs-on-aws-lc-rs-instead-of-ring.md) | TLS runs on aws-lc-rs instead of ring | 0.16.0 | accepted | [#402](https://github.com/chrysaor/jaypay-rs/issues/402) |
| [0102](0102-a-nat-gateway-in-each-zone.md) | A NAT gateway in each zone | 0.16.0 | accepted | [#411](https://github.com/chrysaor/jaypay-rs/issues/411) |
| [0103](0103-terraform-docs-writes-the-inputs-and-outputs-of-each-module.md) | terraform-docs writes the inputs and outputs of each module, and the gate fails for a missing description | 0.16.0 | accepted | [#408](https://github.com/chrysaor/jaypay-rs/issues/408) |
| [0104](0104-a-top-up-without-an-address-waits-in-a-table-of-money-query-service.md) | A top-up without an address waits in a table of money-query-service | 0.16.0 | accepted | [#415](https://github.com/chrysaor/jaypay-rs/issues/415) |
| [0105](0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) | CI runs the self-test when the checks can change, and the backend tests in three jobs | 0.16.0 | accepted | [#418](https://github.com/chrysaor/jaypay-rs/issues/418) |
| [0106](0106-a-reader-parks-a-record-it-does-not-take-in-a-table-of-its-own-database.md) | A reader parks a record it does not take in a table of its own database | 0.16.0 | accepted | [#221](https://github.com/chrysaor/jaypay-rs/issues/221) |
| [0107](0107-the-broker-names-how-long-it-keeps-a-record-and-a-check-compares-it-with-the-inbox.md) | The broker names how long it keeps a record, and a check compares it with the inbox | 0.16.0 | accepted | [#414](https://github.com/chrysaor/jaypay-rs/issues/414) |
| [0108](0108-every-event-has-one-envelope-with-a-version-and-readers-learn-it-a-release-before-producers-write-it.md) | Every event has one envelope with a version, and readers learn it a release before producers write it | 0.16.0 | accepted | [#413](https://github.com/chrysaor/jaypay-rs/issues/413) |
| [0109](0109-the-schemas-of-the-events-are-files-in-the-repository-and-no-registry-server-runs.md) | The schemas of the events are files in the repository, and no registry server runs | 0.16.0 | accepted | [#416](https://github.com/chrysaor/jaypay-rs/issues/416) |
| [0110](0110-the-services-use-the-crate-under-its-new-name-outlast-and-the-previous-release-reads-its-tables-through-views.md) | The services use the crate under its new name outlast, and the previous release reads its tables through views | 0.17.0 | accepted | [#395](https://github.com/chrysaor/jaypay-rs/issues/395) |
| [0111](0111-a-payout-the-bank-paid-twice-is-a-claim-on-its-merchant-in-the-ledger-and-acknowledging-it-marks-the-claim-recovered.md) | A payout the bank paid twice is a claim on its merchant in the ledger, and acknowledging it marks the claim recovered | 0.17.0 | accepted | [#426](https://github.com/chrysaor/jaypay-rs/issues/426) |
| [0112](0112-a-top-up-asks-the-bank-about-a-charge-it-did-not-confirm-and-one-refused-although-the-money-moved-waits-for-a-person.md) | A top-up asks the bank about a charge it did not confirm, and one refused although the money moved waits for a person | 0.17.0 | accepted | [#424](https://github.com/chrysaor/jaypay-rs/issues/424) |
| [0113](0113-a-direct-top-up-that-stays-in-its-clearing-account-is-listed-and-a-person-settles-it-once-with-evidence.md) | A direct top-up that stays in its clearing account is listed, and a person settles it once with evidence | 0.17.0 | accepted | [#428](https://github.com/chrysaor/jaypay-rs/issues/428) |
| [0114](0114-the-readers-of-a-service-are-a-kafka-consumer-group-and-the-broker-holds-their-offsets.md) | The readers of a service are a Kafka consumer group, and the broker holds their offsets | 0.17.0 | accepted | [#69](https://github.com/chrysaor/jaypay-rs/issues/69) |
| [0115](0115-a-notice-of-a-top-up-that-kafka-never-takes-is-set-aside-and-sent-again-with-its-first-id.md) | A notice of a top-up that Kafka never takes is set aside and sent again with its first id | 0.17.0 | accepted | [#427](https://github.com/chrysaor/jaypay-rs/issues/427) |
| [0116](0116-the-delivery-of-the-facts-of-the-ledger-is-checked-by-the-ids-of-the-events-not-by-their-count.md) | The delivery of the facts of the ledger is checked by the ids of the events, not by their count | 0.17.0 | accepted | [#453](https://github.com/chrysaor/jaypay-rs/issues/453) |
| [0117](0117-a-hold-has-an-authorized-a-captured-and-a-released-amount-from-its-first-release-and-only-whole-captures-are-allowed-at-first.md) | A hold has an authorized, a captured and a released amount from its first release, and only whole captures are allowed at first | 0.17.0 | accepted | [#358](https://github.com/chrysaor/jaypay-rs/issues/358) |
| [0118](0118-the-identity-and-the-result-of-a-financial-command-are-kept-as-long-as-the-financial-record.md) | The identity and the result of a financial command are kept as long as the financial record | 0.17.0 | accepted | [#359](https://github.com/chrysaor/jaypay-rs/issues/359) |
| [0119](0119-a-credit-that-is-not-known-alerts-after-five-minutes-and-is-reviewed-by-a-person-after-thirty-and-the-inquiry-goes-on.md) | A credit that is not known alerts after five minutes and is reviewed by a person after thirty, and the inquiry goes on | 0.17.0 | accepted | [#360](https://github.com/chrysaor/jaypay-rs/issues/360) |
| [0120](0120-postgresql-runs-without-jit.md) | PostgreSQL runs without JIT | 0.17.0 | accepted | [#448](https://github.com/chrysaor/jaypay-rs/issues/448) |
| [0121](0121-the-comparison-of-the-bank-balance-keeps-its-sums-and-reads-what-came-since.md) | The comparison of the bank balance keeps its sums and reads what came since | 0.17.0 | accepted | [#457](https://github.com/chrysaor/jaypay-rs/issues/457) |
| [0122](0122-an-entry-keeps-the-number-it-is-counted-up-to.md) | An entry keeps the number it is counted up to | 0.17.0 | accepted | [#451](https://github.com/chrysaor/jaypay-rs/issues/451) |
| [0123](0123-a-statement-runs-for-ten-seconds-at-most.md) | A statement runs for ten seconds at most, and the oldest transaction and the dead rows of the queues are measured | 0.17.0 | accepted | [#458](https://github.com/chrysaor/jaypay-rs/issues/458) |
| [0124](0124-one-sender-carries-sixteen-steps-of-a-top-up-at-once.md) | One sender carries sixteen steps of a top-up at once and writes them in one transaction | 0.17.0 | accepted | [#461](https://github.com/chrysaor/jaypay-rs/issues/461) |
| [0125](0125-a-service-works-on-64-requests-at-once-and-refuses-the-rest.md) | A service works on 64 requests at once and refuses the rest at once | 0.17.0 | accepted | [#468](https://github.com/chrysaor/jaypay-rs/issues/468) |
| [0126](0126-the-notice-of-a-top-up-is-read-from-the-events-of-its-wallet-by-four-parts.md) | The notice of a top-up is read from the events of its wallet by four parts | 0.17.0 | accepted | [#159](https://github.com/chrysaor/jaypay-rs/issues/159) |
| [0127](0127-a-request-that-got-no-connection-from-a-database-that-does-not-answer-is-told-to-come-again.md) | A request that got no connection from a database that does not answer is told to come again | 0.17.0 | accepted | [#471](https://github.com/chrysaor/jaypay-rs/issues/471) |
| [0128](0128-a-command-to-the-ledger-is-recorded-with-a-fingerprint-of-its-payload.md) | A command to the ledger is recorded with a fingerprint of its payload | 0.18.0 | accepted | [#355](https://github.com/chrysaor/jaypay-rs/issues/355) |
| [0129](0129-the-code-of-the-ledger-keeps-the-balance-row-of-a-merchant-and-no-trigger-does.md) | The code of the ledger keeps the balance row of a merchant, and no trigger does | 0.18.0 | accepted | [#356](https://github.com/chrysaor/jaypay-rs/issues/356) |
| [0130](0130-the-security-jobs-run-by-what-changed-behind-one-gate.md) | The security jobs run by what changed, behind one gate | 0.19.0 | accepted | [#489](https://github.com/chrysaor/jaypay-rs/issues/489) |
| [0131](0131-npm-runs-no-install-script-and-waits-for-a-new-release.md) | npm runs no install script and waits for a new release | 0.19.0 | accepted | [#490](https://github.com/chrysaor/jaypay-rs/issues/490) |
| [0132](0132-security-notices-go-to-two-channels-and-hold-counts-and-links.md) | Security notices go to two channels and hold counts and links | 0.19.0 | accepted | [#491](https://github.com/chrysaor/jaypay-rs/issues/491) |
| [0133](0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md) | An image carries its provenance and two SBOMs, and a tag checks the provenance | 0.19.0 | accepted | [#492](https://github.com/chrysaor/jaypay-rs/issues/492) |
| [0134](0134-the-architecture-is-eight-views-of-five-sections-in-three-languages.md) | The architecture is eight views of five sections, in three languages | 0.19.0 | accepted | [#513](https://github.com/chrysaor/jaypay-rs/issues/513) |
| [0135](0135-the-self-test-runs-in-four-jobs-and-not-for-a-line-of-the-changelog-alone.md) | The self-test runs in four jobs, and not for a line of the changelog alone | 0.19.0 | accepted | [#515](https://github.com/chrysaor/jaypay-rs/issues/515) |
| [0136](0136-a-pull-request-carries-the-labels-of-its-issue-and-a-workflow-labels-it-by-its-files.md) | A pull request carries the labels of its issue, and a workflow labels it by its files | 0.19.0 | accepted | [#517](https://github.com/chrysaor/jaypay-rs/issues/517) |
| [0137](0137-a-workflow-closes-the-issue-a-merged-pull-request-names.md) | A workflow closes the issue a merged pull request names | 0.19.0 | accepted | [#523](https://github.com/chrysaor/jaypay-rs/issues/523) |
| [0138](0138-the-code-of-the-ledger-checks-an-entry-before-it-is-recorded-and-no-function-or-trigger-of-the-database-does.md) | The code of the ledger checks an entry before it is recorded, and no function or trigger of the database does | 0.19.0 | accepted | [#357](https://github.com/chrysaor/jaypay-rs/issues/357) |
| [0139](0139-banking-service-has-no-registration-of-a-bank-account-that-skips-the-checks.md) | banking-service has no registration of a bank account that skips the checks | 0.19.0 | accepted | [#543](https://github.com/chrysaor/jaypay-rs/issues/543) |
| [0140](0140-a-hold-sets-money-of-a-wallet-aside-and-names-where-its-capture-goes.md) | A hold sets money of a wallet aside and names where its capture goes | 0.19.0 | accepted | [#358](https://github.com/chrysaor/jaypay-rs/issues/358) |
| [0141](0141-an-entry-that-cannot-be-posted-has-its-own-error-and-a-row.md) | An entry that cannot be posted has its own error and a row | 0.19.0 | accepted | [#546](https://github.com/chrysaor/jaypay-rs/issues/546) |
| [0142](0142-a-hold-on-what-a-merchant-is-owed-is-released-or-expires-and-is-never-captured.md) | A hold on what a merchant is owed is released or expires and is never captured | 0.19.0 | accepted | [#358](https://github.com/chrysaor/jaypay-rs/issues/358) |
| [0143](0143-each-posted-entry-of-the-ledger-is-told-as-one-fact-through-the-outbox.md) | Each posted entry of the ledger is told as one fact through the outbox | 0.19.0 | accepted | [#359](https://github.com/chrysaor/jaypay-rs/issues/359) |
| [0144](0144-a-resource-seen-outside-gets-a-uuid-v7-public-id-and-keeps-its-bigint-key-inside.md) | A resource seen outside gets a UUID v7 public id and keeps its bigint key inside | 0.19.0 | accepted | [#557](https://github.com/chrysaor/jaypay-rs/issues/557) |
| [0145](0145-the-zap-baseline-scan-fails-on-every-finding-it-does-not-accept-with-a-reason.md) | The ZAP baseline scan fails on every finding it does not accept with a reason | 0.19.0 | accepted | [#493](https://github.com/chrysaor/jaypay-rs/issues/493) |
| [0146](0146-a-payout-keeps-the-fee-it-was-checked-against-outside-its-fingerprint.md) | A payout keeps the fee it was checked against, outside its fingerprint | 0.19.0 | accepted | [#359](https://github.com/chrysaor/jaypay-rs/issues/359) |
| [0147](0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md) | The top-up saga moves to a new wallet-service that calls the ledger under the identity of the top-up | 0.19.0 | accepted | [#360](https://github.com/chrysaor/jaypay-rs/issues/360) |
| [0148](0148-the-hold-and-the-release-of-a-top-up-take-a-key-no-request-id-can-have.md) | The hold and the release of a top-up take a key no request id can have | 0.19.0 | accepted | [#360](https://github.com/chrysaor/jaypay-rs/issues/360) |
| [0149](0149-the-local-cluster-runs-the-environment-local-only.md) | The local cluster runs the environment local only | 0.19.0 | accepted | [#574](https://github.com/chrysaor/jaypay-rs/issues/574) |
| [0150](0150-a-caller-voids-a-change-the-ledger-cannot-post-and-stops-sending-it-again.md) | A caller voids a change the ledger cannot post and stops sending it again | 0.19.0 | accepted | [#546](https://github.com/chrysaor/jaypay-rs/issues/546) |
| [0151](0151-ci-runs-the-whole-gate-on-every-pull-request-and-an-agent-runs-the-affected-scope.md) | CI runs the whole gate on every pull request, and an agent runs the affected scope | 0.19.0 | accepted | [#584](https://github.com/chrysaor/jaypay-rs/issues/584) |
| [0152](0152-the-gate-checks-the-path-filter-of-the-security-workflow-against-pull-requests-of-one-part.md) | The gate checks the path filter of the security workflow against pull requests of one part | 0.19.0 | accepted | [#489](https://github.com/chrysaor/jaypay-rs/issues/489) |
| [0153](0153-ci-caches-the-cargo-build-and-runs-the-backend-tests-in-four-jobs.md) | CI caches the Cargo build and runs the backend tests in four jobs | 0.20.0 (unreleased) | accepted | [#606](https://github.com/chrysaor/jaypay-rs/issues/606) |
| [0154](0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md) | Kyverno checks the provenance of the images of this repository at admission | 0.20.0 (unreleased) | accepted | [#588](https://github.com/chrysaor/jaypay-rs/issues/588) |
| [0155](0155-a-large-feature-or-a-change-of-the-architecture-is-validated-in-three-steps-and-the-owner-confirms-it-before-the-merge.md) | A large feature or a change of the architecture is validated in three steps and the owner confirms it before the merge | 0.20.0 (unreleased) | accepted | [#609](https://github.com/chrysaor/jaypay-rs/issues/609) |
