# Decisions

Browse the [Rust releases](#archive) or the [legacy Java decisions](archive/legacy/README.md). Each project has its own decision numbers. Use the [record format](#format) for a new decision.

## Index

Unreleased decisions stay here until their release ships. The release column names the target version.

| # | Decision | Release | Status | Evidence |
| --- | --- | --- | --- | --- |
| [0326](0326-membership-verifies-the-injected-key-before-starting.md) | Membership verifies the injected key before starting | 0.24.0 (unreleased) | proposed | [#1232](https://github.com/chrysaor/jaypay-rs/issues/1232) |
| [0325](0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md) | A merchant is paid by batch and in no other way | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0324](0324-the-value-files-switch-the-payouts-by-batch-on.md) | The value files switch the payouts by batch on | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0323](0323-the-sender-of-one-payout-for-each-payment-is-deleted.md) | The sender of one payout for each payment is deleted | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0322](0322-a-database-with-old-payouts-that-are-not-ended-does-not-start-and-the-ended-ones-are-kept-in-a-table-of-their-own.md) | A database with old payouts that are not ended does not start, and the ended ones are kept in a table of their own | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0321](0321-the-default-compose-stack-proves-service-identity.md) | The default Compose stack proves service identity | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0320](0320-an-environment-on-0-23-0-does-not-go-back-to-the-old-payouts.md) | An environment on 0.23.0 does not go back to the old payouts | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0319](0319-a-batch-is-one-payout-in-the-lists-the-report-and-the-alert.md) | A batch is one payout in the lists, the report and the alert | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0318](0318-a-restore-of-the-bank-database-is-tested-with-a-real-backup-and-the-cutover-has-a-model.md) | A restore of the bank database is tested with a real backup, and the cutover has a model | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0317](0317-the-rehearsal-makes-the-states-of-the-old-sender-with-held-locks-and-writes-no-row.md) | The rehearsal makes the states of the old sender with held locks and writes no row | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0316](0316-the-rehearsal-moves-the-clock-of-the-databases-and-approves-its-limits-as-two-logins.md) | The rehearsal moves the clock of the databases and approves its limits as two logins | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0315](0315-one-request-closes-the-old-payouts-at-the-ledger-first-and-only-under-the-stop.md) | One request closes the old payouts, at the ledger first and only under the stop | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0314](0314-a-payment-of-the-batches-is-marked-on-its-row-of-payout-preparation.md) | A payment of the batches is marked on its row of `payout_preparation` | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0313](0313-a-first-payout-account-that-was-asked-is-confirmed-and-a-refused-payout-account-is-told.md) | A first payout account that was asked is confirmed, and a refused payout account is told | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0312](0312-a-seed-fixes-the-first-payout-account-and-a-refused-merchant-names-its-own.md) | A seed fixes the first payout account and a refused merchant names its own | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0311](0311-a-payout-account-is-designated-only-after-the-old-sender-is-closed.md) | A payout account is designated only after the old sender is closed | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0310](0310-the-check-of-the-payments-compares-the-fee-of-a-payout-when-both-sides-keep-one.md) | The check of the payments compares the fee of a payout when both sides keep one | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0309](0309-a-recorded-payout-the-old-sender-never-tried-is-handed-over-or-settled.md) | A recorded payout the old sender never tried is handed over or settled | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0308](0308-the-forecast-of-a-merchant-adds-its-busiest-day-for-each-day-of-the-stop.md) | The forecast of a merchant adds its busiest day for each day of the stop | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0307](0307-a-payout-the-old-sender-never-tried-is-raised-with-the-mark-of-a-handover.md) | A payout the old sender never tried is raised with the mark of a handover | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0306](0306-one-request-of-the-staff-hands-one-payout-of-the-old-sender-over.md) | One request of the staff hands one payout of the old sender over | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0305](0305-a-handover-is-marked-at-the-payment-before-the-ledger-is-asked.md) | A handover is marked at the payment before the ledger is asked | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0304](0304-a-payout-is-handed-over-to-the-batches-under-the-lock-of-its-confirmation.md) | A payout is handed over to the batches under the lock of its confirmation | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0303](0303-a-transfer-of-the-old-sender-is-proved-by-the-record-and-the-bank-after-the-closure.md) | A transfer of the old sender is proved by the record and the bank after the closure | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0302](0302-a-payout-of-the-old-sender-is-judged-by-all-its-attempts.md) | A payout of the old sender is judged by all its attempts | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0301](0301-the-list-of-inputs-says-which-payout-goes-into-a-batch.md) | The list of inputs says which payout goes into a batch | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0300](0300-the-single-grant-of-the-ledger-is-closed-under-the-lock-of-the-budget.md) | The single grant of the ledger is closed under the lock of the budget | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0299](0299-the-old-payout-sender-is-closed-where-the-bank-is-written.md) | The old payout sender is closed where the bank is written | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0298](0298-the-bank-compares-the-holder-of-a-merchant-account-by-its-business-number.md) | The bank compares the holder of a merchant account by its business number | 0.23.0 (unreleased) | accepted | [#1087](https://github.com/chrysaor/jaypay-rs/issues/1087) |
| [0297](0297-rehearse-durable-claims-for-image-notices.md) | Rehearse durable claims for image notices | 0.23.0 (unreleased) | accepted | [#1021](https://github.com/chrysaor/jaypay-rs/issues/1021) |
| [0296](0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md) | A merchant has a payout account of its own, checked where the money leaves | 0.23.0 (unreleased) | accepted | [#1160](https://github.com/chrysaor/jaypay-rs/issues/1160) |
| [0295](0295-rehearse-trivy-operator-before-installation.md) | Rehearse Trivy Operator before installation | 0.23.0 (unreleased) | accepted | [#1021](https://github.com/chrysaor/jaypay-rs/issues/1021) |
| [0294](0294-a-pull-request-tests-the-services-it-affects-and-main-tests-all.md) | A pull request tests the services it affects, and main tests all | 0.23.0 (unreleased) | accepted | [#1152](https://github.com/chrysaor/jaypay-rs/issues/1152) |
| [0293](0293-main-smoke-can-reuse-verified-build-dependencies.md) | Main Smoke can reuse verified build dependencies | 0.24.0 (unreleased) | accepted | [#396](https://github.com/chrysaor/jaypay-rs/issues/396) |
| [0292](0292-settlement-verifies-external-postgresql-over-tls.md) | Settlement verifies external PostgreSQL over TLS | 0.24.0 (unreleased) | accepted | [#194](https://github.com/chrysaor/jaypay-rs/issues/194) |
| [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) | A merchant is paid once a banking day by one transfer for many payments | 0.23.0 (unreleased) | accepted, "registered after the return" and an account compared by its registration superseded by [0296](0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md), the switches that keep the batches off superseded by [0323](0323-the-sender-of-one-payout-for-each-payment-is-deleted.md) and [0325](0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0290](0290-settlement-reads-the-journal-of-the-ledger-from-its-own-place-to-hear-of-a-return.md) | Settlement reads the journal of the ledger from its own place to hear of a return | 0.23.0 (unreleased) | accepted | [#1088](https://github.com/chrysaor/jaypay-rs/issues/1088) |
| [0289](0289-the-lists-of-the-payouts-show-a-prepared-payout-beside-one-of-the-old-sender.md) | The lists of the payouts show a prepared payout beside one of the old sender | 0.23.0 (unreleased) | superseded by 0319 | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0288](0288-the-local-argocd-dashboard-uses-kind-and-team-access-uses-oidc.md) | The local Argo CD dashboard uses kind and team access uses OIDC | 0.23.0 (unreleased) | accepted | [#1117](https://github.com/chrysaor/jaypay-rs/issues/1117) |
| [0287](0287-staff-check-the-members-of-before-against-the-bank-page-by-page.md) | Staff check the members of before against the bank, page by page | 0.23.0 (unreleased) | accepted | [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095) |
| [0286](0286-payment-service-reads-that-the-ledger-closed-a-payout-and-takes-it-to-no-sender.md) | payment-service reads that the ledger closed a payout and takes it to no sender | 0.23.0 (unreleased) | accepted, the end of a closed payout in 0.23.0 superseded by [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0285](0285-banking-service-delivers-a-proven-refusal-and-records-an-answer-of-the-bank-only-when-it-changes.md) | banking-service delivers a proven refusal and records an answer of the bank only when it changes | 0.23.0 (unreleased) | accepted | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0284](0284-the-ledger-closes-a-reservation-on-a-proven-refusal-and-records-how-it-closed.md) | The ledger closes a reservation on a proven refusal and records how it closed | 0.23.0 (unreleased) | accepted, the wait of a refused payout for 0.24.0 superseded by [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0283](0283-only-a-merchant-that-was-admitted-and-is-switched-on-is-paid-out.md) | Only a merchant that was admitted and is switched on is paid out | 0.23.0 (unreleased) | accepted | [#1093](https://github.com/chrysaor/jaypay-rs/issues/1093) |
| [0282](0282-a-merchant-is-a-member-that-was-admitted-with-a-checked-account.md) | A merchant is a member that was admitted with a checked account | 0.23.0 (unreleased) | accepted | [#1093](https://github.com/chrysaor/jaypay-rs/issues/1093) |
| [0281](0281-a-sign-up-stores-a-member-that-is-not-valid-until-it-registers-a-bank-account.md) | A sign-up stores a member that is not valid until it registers a bank account | 0.23.0 (unreleased) | accepted | [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095) |
| [0280](0280-a-registration-tells-membership-service-and-a-job-tells-again-for-a-day.md) | A registration tells membership-service, and a job tells again for a day | 0.23.0 (unreleased) | accepted | [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095) |
| [0279](0279-a-member-becomes-valid-by-a-notice-of-a-confirmed-bank-account-and-by-no-edit.md) | A member becomes valid by a notice of a confirmed bank account and by no edit | 0.23.0 (unreleased) | accepted | [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095) |
| [0278](0278-banking-service-chooses-the-account-of-a-payout.md) | banking-service chooses the account of a payout | 0.23.0 (unreleased) | accepted, one attempt for one payment superseded by [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md), an attempt that keeps its account whatever comes and the current account of the member as the account of a payout superseded by [0296](0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md) | [#1087](https://github.com/chrysaor/jaypay-rs/issues/1087) |
| [0277](0277-the-ledger-takes-money-that-comes-back-whatever-the-state-of-the-member.md) | The ledger takes money that comes back whatever the state of the member | 0.23.0 (unreleased) | accepted | [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095) |
| [0276](0276-the-bank-confirms-an-account-where-it-is-registered-and-each-refusal-has-its-own-code.md) | The bank confirms an account where it is registered, and each refusal has its own code | 0.23.0 (unreleased) | accepted, the guards for the rows of before removed by [0278](0278-banking-service-chooses-the-account-of-a-payout.md) | [#1087](https://github.com/chrysaor/jaypay-rs/issues/1087) |
| [0275](0275-a-top-up-without-a-registered-account-is-refused-before-it-starts.md) | A top-up without a registered account is refused before it starts | 0.23.0 (unreleased) | accepted | [#1094](https://github.com/chrysaor/jaypay-rs/issues/1094) |
| [0274](0274-review-the-architecture-diagram-in-the-issue.md) | Review the architecture diagram in the issue | 0.23.0 (unreleased) | accepted | [#1091](https://github.com/chrysaor/jaypay-rs/issues/1091) |
| [0273](0273-rehearse-oci-chart-rendering-locally.md) | Rehearse OCI chart rendering locally | 0.24.0 (unreleased) | accepted | [#194](https://github.com/chrysaor/jaypay-rs/issues/194) |
| [0272](0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md) | An open reservation is granted again, and a key is sent only while the bank has no record of it | 0.23.0 (unreleased) | accepted, the account as a term of the request superseded by [0278](0278-banking-service-chooses-the-account-of-a-payout.md), one key for one payment and D3 superseded by [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| [0271](0271-wallet-service-forgets-every-message-it-handled-after-14-days.md) | wallet-service forgets every message it handled after 14 days | 0.23.0 (unreleased) | accepted | [#457](https://github.com/chrysaor/jaypay-rs/issues/457) |
| [0270](0270-the-days-read-are-judged-from-parts-of-5000-inside-one-transaction.md) | The days read are judged from parts of 5,000 inside one transaction | 0.23.0 (unreleased) | accepted | [#961](https://github.com/chrysaor/jaypay-rs/issues/961) |
| [0269](0269-rehearse-proven-service-identity-in-compose.md) | Rehearse proven service identity in Compose | 0.23.0 (unreleased) | accepted | [#1076](https://github.com/chrysaor/jaypay-rs/issues/1076) |
| [0268](0268-one-scheduled-job-is-started-by-a-cronjob-and-a-service-without-one-starts-it-itself.md) | One scheduled job is started by a CronJob, and a service without one starts it itself | 0.23.0 (unreleased) | accepted | [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038) |
| [0267](0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md) | The checks against the ledger run in a process of their own | 0.23.0 (unreleased) | accepted | [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038) |
| [0266](0266-rehearse-running-image-matches-offline.md) | Rehearse running image matches offline | 0.23.0 (unreleased) | accepted | [#1021](https://github.com/chrysaor/jaypay-rs/issues/1021) |
| [0265](0265-the-old-remittances-are-read-again-in-a-lap-and-what-it-finds-is-listed.md) | The old remittances are read again in a lap, and what it finds is listed | 0.23.0 (unreleased) | accepted | [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| [0264](0264-the-lap-over-the-remittances-reads-the-whole-journal-by-key-and-keeps-only-entries-alone-that-are-new.md) | The lap over the remittances reads the whole journal by key, and keeps only entries alone that are new | 0.23.0 (unreleased) | accepted | [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| [0263](0263-a-finding-of-a-remittance-is-accepted-as-it-is-shown-and-an-entry-alone-only-after-the-ledger-was-asked.md) | A finding of a remittance is accepted as it is shown, and an entry alone only after the ledger was asked | 0.23.0 (unreleased) | accepted | [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| [0262](0262-a-pass-over-the-remittances-walks-the-new-entries-compares-the-listed-remittances-and-looks-again-at-those-that-moved.md) | A pass over the remittances walks the new entries, compares the listed remittances and looks again at those that moved | 0.23.0 (unreleased) | accepted | [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| [0261](0261-replay-a-stable-dev-payment-window.md) | Replay a stable Dev payment window | 0.23.0 (unreleased) | accepted | [#788](https://github.com/chrysaor/jaypay-rs/issues/788) |
| [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md) | A scheduled job starts once in a slot, and a pause ends its open run incomplete | 0.23.0 (unreleased) | accepted | [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038) |
| [0259](0259-a-remittance-is-judged-against-the-entries-its-state-asks-for-and-stays-listed-until-both-rest.md) | A remittance is judged against the entries its state asks for and stays listed until both rest | 0.23.0 (unreleased) | accepted | [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| [0258](0258-the-old-top-ups-and-the-old-entries-are-read-again-in-a-lap-that-begins-anew-when-the-ledger-went-back.md) | The old top-ups and the old entries are read again in a lap that begins anew when the ledger went back | 0.23.0 (unreleased) | accepted | [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| [0257](0257-a-pass-over-the-top-ups-reads-the-new-entries-the-listed-top-ups-and-the-open-findings.md) | A pass over the top-ups reads the new entries, the listed top-ups and the open findings | 0.23.0 (unreleased) | accepted | [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| [0256](0256-one-workload-environment-per-cluster.md) | One workload environment per cluster | 0.23.0 (unreleased) | accepted | [#788](https://github.com/chrysaor/jaypay-rs/issues/788) |
| [0255](0255-the-walk-of-the-journal-hands-the-entries-of-payouts-to-the-list-of-the-payouts.md) | The walk of the journal hands the entries of payouts to the list of the payouts | 0.23.0 (unreleased) | accepted | [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| [0254](0254-review-merchant-receivables-before-posting.md) | Review merchant receivables before posting | 0.23.0 (unreleased) | accepted | [#425](https://github.com/chrysaor/jaypay-rs/issues/425) |
| [0253](0253-the-old-payments-are-read-again-in-a-lap-at-the-end-of-each-pass.md) | The old payments are read again in a lap at the end of each pass | 0.23.0 (unreleased) | accepted | [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| [0252](0252-the-code-kept-for-0-21-0-is-gone-and-a-database-that-was-not-handed-over-is-refused-before-its-tables-are-dropped.md) | The code kept for 0.21.0 is gone, and a database that was not handed over is refused before its tables are dropped | 0.23.0 (unreleased) | accepted | [#963](https://github.com/chrysaor/jaypay-rs/issues/963) |
| [0251](0251-the-pass-over-the-payments-judges-their-payouts-and-a-payout-that-started-waits-in-a-list.md) | The pass over the payments judges their payouts, and a payout that started waits in a list until it agrees | 0.23.0 (unreleased) | accepted | [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| [0249](0249-times-on-a-screen-are-in-utc-until-a-person-chooses-a-zone.md) | Times on a screen are in UTC until a person chooses a zone | 0.23.0 (unreleased) | accepted | [#785](https://github.com/chrysaor/jaypay-rs/issues/785) |
| [0247](0247-a-release-is-the-list-of-digests-its-tag-names.md) | A release is the list of digests its tag names, and `prod` takes only a locked one | 0.23.0 (unreleased) | open | [#945](https://github.com/chrysaor/jaypay-rs/issues/945) |
| [0241](0241-settle-a-prepared-payment-on-ledger-evidence.md) | Settle a prepared payment on ledger evidence | 0.23.0 (unreleased) | accepted | [#995](https://github.com/chrysaor/jaypay-rs/issues/995) |
| [0243](0243-banking-records-the-approval-with-the-transfer.md) | Banking records the approval with the transfer | 0.23.0 (unreleased) | accepted | [#995](https://github.com/chrysaor/jaypay-rs/issues/995) |
| [0244](0244-two-logins-for-a-payout-limit.md) | Two logins for a payout limit | 0.23.0 (unreleased) | accepted, the shape of the limits superseded by [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) | [#995](https://github.com/chrysaor/jaypay-rs/issues/995) |
| [0245](0245-release-unresolved-usage-on-a-proven-cancellation.md) | Release unresolved usage on a proven cancellation | 0.23.0 (unreleased) | accepted | [#995](https://github.com/chrysaor/jaypay-rs/issues/995) |
| [0248](0248-one-business-time-zone-for-every-day-the-services-count-by.md) | One business time zone, `Asia/Tokyo` unless set, decides every day the services count by | 0.23.0 (unreleased) | open | [#796](https://github.com/chrysaor/jaypay-rs/issues/796) |
| [0246](0246-release-flow-with-one-main-branch.md) | Release Flow with one main branch, and a backport as the only pull request into a release branch | 0.23.0 (unreleased) | open | [#945](https://github.com/chrysaor/jaypay-rs/issues/945) |
| [0250](0250-claim-a-top-up-before-charging-the-bank.md) | Claim a top-up before charging the bank | 0.23.0 (unreleased) | accepted | [#706](https://github.com/chrysaor/jaypay-rs/issues/706) |
| [0188](0188-release-candidates-use-the-gate-of-the-same-push.md) | Release candidates use the gate of the same push | 0.24.0 | open | [#396](https://github.com/chrysaor/jaypay-rs/issues/396) |

## Archive

### Rust releases

| Release | Released | Records |
| --- | --- | ---: |
| [0.22.0](archive/0.22.0/README.md) | 2026-12-25 | 44 |
| [0.21.0](archive/0.21.0/README.md) | 2026-12-21 | 26 |
| [0.20.0](archive/0.20.0/README.md) | 2026-12-17 | 17 |
| [0.19.0](archive/0.19.0/README.md) | 2026-12-13 | 23 |
| [0.18.0](archive/0.18.0/README.md) | 2026-12-11 | 2 |
| [0.17.0](archive/0.17.0/README.md) | 2026-12-11 | 18 |
| [0.16.0](archive/0.16.0/README.md) | 2026-12-09 | 10 |
| [0.15.0](archive/0.15.0/README.md) | 2026-12-08 | 28 |
| [0.14.0](archive/0.14.0/README.md) | 2026-12-07 | 30 |
| [0.13.0](archive/0.13.0/README.md) | 2026-12-05 | 6 |
| [0.12.0](archive/0.12.0/README.md) | 2026-12-04 | 9 |
| [0.11.0](archive/0.11.0/README.md) | 2026-12-03 | 6 |
| [0.10.0](archive/0.10.0/README.md) | 2026-12-02 | 18 |

### Legacy Java

The [Java index](archive/legacy/README.md) groups the original records by release from 0.1.0 through 0.9.0. Links open the source at the [v0.9.0 tag](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md).

### After a release

On `main`, move the records for the released version to `archive/X.Y.Z/` with their index rows. Keep each number, filename, status and evidence. Update relative links in the records and all incoming links, including translated views. Add the release to the table above and run `make verify STEPS=docs`. The limit of 100 records in this folder still applies. See [decision 0202](archive/0.22.0/0202-archive-decisions-by-release.md).

## When to write one

Add a record in the PR that makes the decision when any of these is true:

- The PR picks one of two or more options that an issue or a review named.
- It adds a component, a workload, a Kafka topic or a tool, or removes one.
- It changes a rule in `CLAUDE.md`, `CONTRIBUTING.md` or the gate.
- It undoes or replaces an earlier decision. Mark the old record `superseded` and link the new one.

A bug fix that follows the existing design does not need one. Write down only what the issue, the PR or the owner says. When the reason for a choice is not written anywhere, ask before you record it.

## Format

Name the file `NNNN-short-name.md` with the next free number, and add it to the unreleased index above. Use these sections, in this order:

| Section | What it says |
| --- | --- |
| Release | The release the decision went into, as `X.Y.Z`. For a new decision on `main`, use `X.Y.Z (unreleased)` in the record and its row until release |
| Status | `accepted`, `proposed`, `superseded by NNNN`, or `open` |
| Context | The situation and the problem, with the evidence |
| Options | The options that were on the table. Say so when only one was recorded |
| Decision | What was chosen and how it works now |
| What we gave up | The costs, limits and leftovers the choice accepted |
| When to decide again | The event or the open issue that would reopen it |
| Links | The issues and PRs |

Keep it to one page. Leave out secrets, account values and request examples that would work as an attack.
