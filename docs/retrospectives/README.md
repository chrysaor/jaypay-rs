# Retrospectives

One file for each bug that was worth learning from, in the format of [the Java version's retrospectives](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/retrospectives/README.md), which also holds the retrospectives up to 0.9.0.

## List

| Date | Retrospective | Fixed in |
| --- | --- | --- |
| 2026-12-01 | [Three Dependabot PRs merged with failed checks](2026-12-01-dependabot-merged-with-failed-checks.md) | [#8](https://github.com/chrysaor/jaypay-rs/pull/8) |
| 2026-12-01 | [A test lost the log line it asserted on](2026-12-01-log-line-lost-between-test-threads.md) | [#45](https://github.com/chrysaor/jaypay-rs/pull/45) |
| 2026-12-01 | [A self-test case assumed that banking-service has no Rust code](2026-12-01-selftest-case-assumed-a-service-without-rust-code.md) | [#52](https://github.com/chrysaor/jaypay-rs/pull/52) |
| 2026-12-01 | [The saga tests failed when the clock of the Docker VM stepped back](2026-12-01-saga-tests-failed-when-the-vm-clock-stepped-back.md) | [#53](https://github.com/chrysaor/jaypay-rs/issues/53) |
| 2026-12-02 | [The durably tests hung when the clock of the Docker VM stepped back](2026-12-02-durably-tests-hung-when-the-vm-clock-stepped-back.md) | [#61](https://github.com/chrysaor/jaypay-rs/issues/61) |
| 2026-12-02 | [make verify hung for ten hours on a connection that never answered](2026-12-02-verify-hung-on-a-connection-that-never-answered.md) | [#60](https://github.com/chrysaor/jaypay-rs/issues/60) |
| 2026-12-02 | [The flow steps of the Rust services left the trace of their request](2026-12-02-flow-steps-left-the-trace-of-their-request.md) | [#59](https://github.com/chrysaor/jaypay-rs/issues/59) |
| 2026-12-02 | [A self-test case failed on the first release branch](2026-12-02-selftest-case-failed-on-the-first-release-branch.md) | [#79](https://github.com/chrysaor/jaypay-rs/issues/79) |
| 2026-12-02 | [The first release candidate could not push its images](2026-12-02-first-release-candidate-could-not-push-its-images.md) | [#79](https://github.com/chrysaor/jaypay-rs/issues/79) |
| 2026-12-03 | [The local cluster check failed five times on a full disk and a busy host](2026-12-03-local-cluster-check-failed-on-a-full-disk-and-a-busy-host.md) | [#66](https://github.com/chrysaor/jaypay-rs/issues/66) |
| 2026-12-03 | [A banking-service test failed when a random id held the digits of its account number](2026-12-03-banking-test-failed-on-a-random-id-that-held-909.md) | [#100](https://github.com/chrysaor/jaypay-rs/issues/100) |
| 2026-12-03 | [A customer topped their own wallet up without a bank withdrawal](2026-12-03-customer-topped-up-without-a-bank-withdrawal.md) | [#113](https://github.com/chrysaor/jaypay-rs/issues/113) |
| 2026-12-03 | [A service hung on a connection to its database and restarted](2026-12-03-a-service-hung-on-a-database-connection-and-restarted.md) | [#137](https://github.com/chrysaor/jaypay-rs/issues/137) |
| 2026-12-03 | [traffic-generator posted its credentials to whatever address the sign-in page named](2026-12-03-traffic-generator-posted-credentials-to-any-form-address.md) | [#139](https://github.com/chrysaor/jaypay-rs/issues/139) |
| 2026-12-04 | [A log level above INFO dropped the traces of a service](2026-12-04-a-log-level-above-info-dropped-the-traces.md) | [#142](https://github.com/chrysaor/jaypay-rs/issues/142) |
| 2026-12-04 | [A self-test failure was reported as a pass](2026-12-04-a-self-test-failure-was-reported-as-a-pass.md) | [#141](https://github.com/chrysaor/jaypay-rs/issues/141) |
| 2026-12-04 | [The Collector stored the root token that Vault prints at its start](2026-12-04-the-collector-stored-the-root-token-of-vault.md) | [#150](https://github.com/chrysaor/jaypay-rs/issues/150) |
| 2026-12-05 | [The first real plan refused the roles of GitHub Actions](2026-12-05-the-first-real-plan-refused-the-roles-of-github-actions.md) | [#180](https://github.com/chrysaor/jaypay-rs/issues/180) |
| 2026-12-05 | [A dependency could not write to its volume on EKS](2026-12-05-a-dependency-could-not-write-to-its-volume-on-eks.md) | [#196](https://github.com/chrysaor/jaypay-rs/issues/196) |
| 2026-12-06 | [The EKS cluster enforced no NetworkPolicy](2026-12-06-eks-enforced-no-network-policy.md) | [#202](https://github.com/chrysaor/jaypay-rs/issues/202) |
| 2026-12-06 | [The sweep tests failed when the clock of the Docker VM stepped back](2026-12-06-sweep-tests-failed-when-the-vm-clock-stepped-back.md) | [#213](https://github.com/chrysaor/jaypay-rs/issues/213) |
| 2026-12-06 | [The Collector check failed on a time layout that two log formats shared](2026-12-06-the-collector-check-failed-on-a-time-layout-two-formats-shared.md) | [#252](https://github.com/chrysaor/jaypay-rs/issues/252) |
| 2026-12-06 | [banking-service kept no row of a transfer whose request stopped after the bank was asked](2026-12-06-banking-service-kept-no-row-of-a-transfer-it-had-sent.md) | [#244](https://github.com/chrysaor/jaypay-rs/issues/244) |
| 2026-12-06 | [A refund by hand paid twice when the money had arrived](2026-12-06-a-refund-by-hand-paid-twice-when-the-money-had-arrived.md) | [#256](https://github.com/chrysaor/jaypay-rs/issues/256) |
| 2026-12-06 | [A worker that panicked was gone until the process restarted](2026-12-06-a-worker-that-panicked-was-gone-until-the-process-restarted.md) | [#271](https://github.com/chrysaor/jaypay-rs/issues/271) |
| 2026-12-07 | [A fail point test spawned its sweep before the fail point was armed](2026-12-07-a-fail-point-test-spawned-its-sweep-before-the-fail-point-was-armed.md) | [#301](https://github.com/chrysaor/jaypay-rs/issues/301) |
| 2026-12-07 | [The java_schema tests called nginx before it listened](2026-12-07-the-java-schema-tests-called-nginx-before-it-listened.md) | [#310](https://github.com/chrysaor/jaypay-rs/issues/310) |
| 2026-12-06 | [The sweep of remittances counted an attempt for a remittance it did not drive](2026-12-06-sweep-counted-an-attempt-for-a-remittance-it-did-not-drive.md) | [#255](https://github.com/chrysaor/jaypay-rs/issues/255) |
| 2026-12-07 | [The image build could not find the example of durably-saga](2026-12-07-the-image-build-could-not-find-an-example.md) | [#302](https://github.com/chrysaor/jaypay-rs/issues/302) |
| 2026-12-07 | [The settlement site refused every request that came through the gateway](2026-12-07-the-settlement-site-refused-every-request-that-came-through-the-gateway.md) | [#35](https://github.com/chrysaor/jaypay-rs/issues/35) |
| 2026-12-07 | [Vault lost the token of membership-service after a restart](2026-12-07-vault-lost-the-token-of-membership-service-after-a-restart.md) | [#340](https://github.com/chrysaor/jaypay-rs/issues/340) |
| 2026-12-07 | [The gateway of the cluster answered 500 on every route](2026-12-07-the-gateway-of-the-cluster-answered-500-on-every-route.md) | [#305](https://github.com/chrysaor/jaypay-rs/issues/305) |
| 2026-12-07 | [A reconciliation wrote nothing after the clock of the database went back](2026-12-07-a-reconciliation-wrote-nothing-after-the-clock-of-the-database-went-back.md) | [#325](https://github.com/chrysaor/jaypay-rs/issues/325) |
| 2026-12-07 | [The Kafka tests asked for one send that Kafka answered too late](2026-12-07-the-kafka-tests-asked-for-one-send-that-kafka-answered-too-late.md) | [#277](https://github.com/chrysaor/jaypay-rs/issues/277) |
| 2026-12-07 | [make smoke failed on a ledger with a held top-up](2026-12-07-smoke-failed-on-a-ledger-with-a-held-top-up.md) | [#352](https://github.com/chrysaor/jaypay-rs/issues/352) |
| 2026-12-08 | [Thirteen alerts reached Alertmanager without a severity](2026-12-08-thirteen-alerts-reached-alertmanager-without-a-severity.md) | [#364](https://github.com/chrysaor/jaypay-rs/issues/364) |
| 2026-12-08 | [Two approvals of one checkout session at the same moment could answer 500](2026-12-08-two-approvals-of-one-session-could-answer-500.md) | [#388](https://github.com/chrysaor/jaypay-rs/issues/388) |
| 2026-12-09 | [A top-up without an address was left out of the region total for good](2026-12-09-a-top-up-without-an-address-was-left-out-of-the-region-total-for-good.md) | [#415](https://github.com/chrysaor/jaypay-rs/issues/415) |
| 2026-12-10 | [The comparison of the bank balance ran for 22 minutes and stopped the outbox](2026-12-10-the-comparison-of-the-bank-balance-ran-for-22-minutes-and-stopped-the-outbox.md) | [#457](https://github.com/chrysaor/jaypay-rs/issues/457) |
| 2026-12-10 | [The read of the ledger of each merchant took eleven seconds](2026-12-10-the-read-of-the-ledger-of-each-merchant-took-eleven-seconds.md) | [#451](https://github.com/chrysaor/jaypay-rs/issues/451) |
| 2026-12-10 | [The outbox read all of its table for each message it took](2026-12-10-the-outbox-read-all-of-its-table-for-each-message-it-took.md) | [#461](https://github.com/chrysaor/jaypay-rs/issues/461) |
| 2026-12-11 | [A service held every request that waited and was killed at its memory limit](2026-12-11-a-service-held-every-request-that-waited-and-was-killed-at-its-memory-limit.md) | [#468](https://github.com/chrysaor/jaypay-rs/issues/468) |
| 2026-12-12 | [The tests of the pending accounts failed when the clock of the Docker VM stepped back](2026-12-12-pending-account-tests-failed-when-the-vm-clock-stepped-back.md) | [#538](https://github.com/chrysaor/jaypay-rs/issues/538) |
| 2026-12-12 | [Four more tests relied on the clock of the database moving forward](2026-12-12-four-more-tests-relied-on-the-clock-of-the-database-moving-forward.md) | [#539](https://github.com/chrysaor/jaypay-rs/issues/539) |
| 2026-12-12 | [The notice tests counted a notice that Kafka took twice](2026-12-12-the-notice-tests-counted-a-notice-that-kafka-took-twice.md) | [#560](https://github.com/chrysaor/jaypay-rs/issues/560) |
| 2026-12-12 | [An export test failed when the time of an error held 7890](2026-12-12-an-export-test-failed-when-the-time-of-an-error-held-7890.md) | [#563](https://github.com/chrysaor/jaypay-rs/issues/563) |
| 2026-12-12 | [A top-up could take the entry key of another](2026-12-12-a-top-up-could-take-the-entry-key-of-another.md) | [#360](https://github.com/chrysaor/jaypay-rs/issues/360) |
| 2026-12-13 | [A Kafka reader never took its partition back after a run of errors](2026-12-13-a-kafka-reader-never-took-its-partition-back-after-a-run-of-errors.md) | [#570](https://github.com/chrysaor/jaypay-rs/issues/570) |
| 2026-12-13 | [The memory probe of a load measurement kept running after the measurement ended](2026-12-13-the-memory-probe-of-a-load-measurement-kept-running.md) | [#573](https://github.com/chrysaor/jaypay-rs/issues/573) |
| 2026-12-13 | [A webhook sender failed on the lock of another sender](2026-12-13-a-webhook-sender-failed-on-the-lock-of-another-sender.md) | [#590](https://github.com/chrysaor/jaypay-rs/issues/590) |
| 2026-12-13 | [Sweep tests failed when the VM clock stepped back by two seconds](2026-12-13-sweep-tests-failed-when-the-vm-clock-stepped-back-by-two-seconds.md) | [#592](https://github.com/chrysaor/jaypay-rs/issues/592) |
| 2026-12-13 | [A Kafka reader held its loop on a seek](2026-12-13-a-kafka-reader-held-its-loop-on-a-seek.md) | [#576](https://github.com/chrysaor/jaypay-rs/issues/576) |
| 2026-12-13 | [A sweep test deadlocked on the helper that moves requests back](2026-12-13-a-sweep-test-deadlocked-on-the-helper-that-moves-requests-back.md) | [#605](https://github.com/chrysaor/jaypay-rs/issues/605) |
| 2026-12-14 | [A bank balance test timed out while it filled the ledger](2026-12-14-a-bank-balance-test-timed-out-while-it-filled-the-ledger.md) | [#623](https://github.com/chrysaor/jaypay-rs/issues/623) |
| 2026-12-14 | [The webhook tests of payment-service relied on the clock of the database moving forward](2026-12-14-webhook-tests-relied-on-the-clock-of-the-database-moving-forward.md) | [#640](https://github.com/chrysaor/jaypay-rs/issues/640) |
| 2026-12-15 | [A repeated payment request paid a payment a staff member was closing](2026-12-15-a-repeated-payment-request-paid-a-payment-a-staff-member-was-closing.md) | [#656](https://github.com/chrysaor/jaypay-rs/issues/656) |
| 2026-12-16 | [A reconciliation run could not end after the clock of the database stepped back](2026-12-16-a-reconciliation-run-could-not-end-after-the-clock-of-the-database-stepped-back.md) | [#686](https://github.com/chrysaor/jaypay-rs/issues/686) |
| 2026-12-16 | [A payment of a merchant with a bank account was not settled for eight minutes](2026-12-16-a-payment-of-a-merchant-with-a-bank-account-was-not-settled-for-eight-minutes.md) | [#547](https://github.com/chrysaor/jaypay-rs/issues/547) |
| 2026-12-17 | [The check of the Collector logs could read a line the Collector was still writing](2026-12-17-the-check-of-the-collector-logs-could-read-a-line-the-collector-was-still-writing.md) | [#704](https://github.com/chrysaor/jaypay-rs/issues/704) |
| 2026-12-17 | [The checks of release 0.20.0 failed on a new Go finding and a word of react-router](2026-12-17-the-checks-of-release-0-20-0-failed-on-a-new-go-finding-and-a-word-of-react-router.md) | [#722](https://github.com/chrysaor/jaypay-rs/issues/722) |
| 2026-12-18 | [A verification of the bank balance sums was lost when the clock of the database stepped back](2026-12-18-a-verification-of-the-bank-balance-sums-was-lost-when-the-clock-of-the-database-stepped-back.md) | [#705](https://github.com/chrysaor/jaypay-rs/issues/705) |
| 2026-12-21 | [An older statement could allocate a new request](2026-12-21-an-older-statement-could-allocate-a-new-request.md) | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| 2026-12-21 | [Banking-service refused the ledger's bank balance lookup](2026-12-21-banking-service-refused-the-ledgers-bank-balance-lookup.md) | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| 2026-12-21 | [A test of adjustments counted a revision that a reconciliation run raised](2026-12-21-a-test-of-adjustments-counted-a-revision-that-a-reconciliation-run-raised.md) | [#800](https://github.com/chrysaor/jaypay-rs/issues/800) |
| 2026-12-21 | [A balanced bank statement could contain a duplicate transaction](2026-12-21-a-balanced-bank-statement-could-contain-a-duplicate-transaction.md) | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| 2026-12-21 | [The settlement site assumed who controlled payout stops](2026-12-21-the-settlement-site-assumed-who-controlled-payout-stops.md) | [#832](https://github.com/chrysaor/jaypay-rs/issues/832) |
| 2026-12-21 | [A late bank answer could replace a committed statement](2026-12-21-a-late-bank-answer-could-replace-a-committed-statement.md) | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| 2026-12-21 | [An agreed cash cutoff could miss the statement day](2026-12-21-an-agreed-cash-cutoff-could-miss-the-statement-day.md) | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| 2026-12-21 | [A payment ID alone could release a payout](2026-12-21-a-payment-id-alone-could-release-a-payout.md) | [#830](https://github.com/chrysaor/jaypay-rs/issues/830) |
| 2026-12-22 | [A late test result could change the next time](2026-12-22-a-late-test-result-could-change-the-next-time.md) | [#860](https://github.com/chrysaor/jaypay-rs/issues/860) |
| 2026-12-22 | [A success line could hide a failed background check](2026-12-22-a-success-line-could-hide-a-failed-background-check.md) | [#864](https://github.com/chrysaor/jaypay-rs/issues/864) |
| 2026-12-23 | [A Kafka reader could skip records below an offset past the end](2026-12-23-a-kafka-reader-could-skip-records-below-an-offset-past-the-end.md) | [#837](https://github.com/chrysaor/jaypay-rs/issues/837) |
| 2026-12-23 | [The stopped merchants ignored the page after the handover](2026-12-23-the-stopped-merchants-ignored-the-page-after-the-handover.md) | [#884](https://github.com/chrysaor/jaypay-rs/issues/884) |
| 2026-12-23 | [An entry without a top-up kept only the last page of its evidence](2026-12-23-an-entry-without-a-top-up-kept-only-the-last-page-of-its-evidence.md) | [#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| 2026-12-23 | [A test left an entry without lines beside the reconciliation](2026-12-23-a-test-left-an-entry-without-lines-beside-the-reconciliation.md) | [#748](https://github.com/chrysaor/jaypay-rs/issues/748) |
| 2026-12-23 | [The test ledger kept a stale payout after a refund](2026-12-23-the-test-ledger-kept-a-stale-payout.md) | [#731](https://github.com/chrysaor/jaypay-rs/issues/731) |
| 2026-12-23 | [A ledger check could finish with the read of another run](2026-12-23-reconciliation-read-of-another-run.md) | [#732](https://github.com/chrysaor/jaypay-rs/issues/732) |
| 2026-12-23 | [A closed refund could already be in the ledger](2026-12-23-a-closed-refund-could-already-be-in-the-ledger.md) | [#913](https://github.com/chrysaor/jaypay-rs/issues/913) |
| 2026-12-24 | [A payout inquiry could report a contradiction before the bank answered](2026-12-24-payout-inquiry-reported-a-false-contradiction.md) | [#731](https://github.com/chrysaor/jaypay-rs/issues/731) |
| 2026-12-24 | [A payout receipt and a later hold gave different budget answers](2026-12-24-payout-budget-after-a-receipt.md) | [#732](https://github.com/chrysaor/jaypay-rs/issues/732) |
| 2026-12-24 | [Two checks failed pull requests that had not caused it](2026-12-24-checks-failed-pull-requests-that-had-not-caused-it.md) | [#956](https://github.com/chrysaor/jaypay-rs/issues/956) |
| 2026-12-25 | [A released tool was replaced under the same name twice](2026-12-25-a-released-tool-was-replaced-twice.md) | [#936](https://github.com/chrysaor/jaypay-rs/issues/936) |
| 2026-12-25 | [A merge left its conflict markers in a document](2026-12-25-a-merge-left-its-conflict-markers.md) | [#970](https://github.com/chrysaor/jaypay-rs/pull/970) |
| 2026-12-25 | [One list of exceptions judged two versions of an image](2026-12-25-one-list-of-exceptions-judged-two-versions-of-an-image.md) | [#855](https://github.com/chrysaor/jaypay-rs/issues/855) |
| 2026-12-26 | [A top-up could charge after losing its request id](2026-12-26-a-top-up-charged-after-losing-its-request-id.md) | [#706](https://github.com/chrysaor/jaypay-rs/issues/706) |
| 2026-12-26 | [An entry with an empty owner could stop the pass over the top-ups](2026-12-26-an-entry-with-an-empty-owner-stopped-the-pass-over-the-top-ups.md) | [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| 2026-12-26 | [A lock timeout ended a receivable approval](2026-12-26-a-lock-timeout-ended-a-receivable-approval.md) | [#1030](https://github.com/chrysaor/jaypay-rs/pull/1030) |
| 2026-12-26 | [The reconciliation of the bank statements stayed stopped after a panic](2026-12-26-the-reconciliation-of-the-bank-statements-stayed-stopped-after-a-panic.md) | [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038) |
| 2026-12-26 | [An unreadable image report could hide a failed scan](2026-12-26-unreadable-image-scans.md) | [#1021](https://github.com/chrysaor/jaypay-rs/issues/1021) |
| 2026-12-27 | [A Dev replay passed without the payment port](2026-12-27-missing-payment-port.md) | [#788](https://github.com/chrysaor/jaypay-rs/issues/788) |
| 2026-12-27 | [A parallel query found no room in /dev/shm](2026-12-27-a-parallel-query-found-no-room-in-dev-shm.md) | [#457](https://github.com/chrysaor/jaypay-rs/issues/457) |
| 2026-12-27 | [The smoke counted the processes that Prometheus reads](2026-12-27-the-smoke-counted-the-processes-that-prometheus-reads.md) | [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038) |
| 2026-12-27 | [A healthy Compose gateway returned 500 on the rehearsal route](2026-12-27-compose-gateway-readiness.md) | [#1076](https://github.com/chrysaor/jaypay-rs/issues/1076) |
| 2026-12-27 | [The judgement of the days was one statement that outgrew its limit](2026-12-27-the-judgement-of-the-days-was-one-statement-that-outgrew-its-limit.md) | [#961](https://github.com/chrysaor/jaypay-rs/issues/961) |
| 2026-12-27 | [The answers to the steps of a top-up were never deleted](2026-12-27-the-answers-to-the-steps-of-a-top-up-were-never-deleted.md) | [#457](https://github.com/chrysaor/jaypay-rs/issues/457) |
| 2026-12-28 | [A test took the last deletion for the end of the run](2026-12-28-a-test-took-the-last-deletion-for-the-end-of-the-run.md) | [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038) |
| 2026-12-28 | [A test did not deliver a record again](2026-12-28-a-test-did-not-deliver-a-record-again.md) | [#1105](https://github.com/chrysaor/jaypay-rs/issues/1105) |
| 2026-12-28 | [A test of random orders kept the reason of before](2026-12-28-a-test-of-random-orders-kept-the-reason-of-before.md) | [#1093](https://github.com/chrysaor/jaypay-rs/issues/1093) |
| 2026-12-28 | [A Dev replay passed without payment traffic](2026-12-28-dev-replay-without-payment-traffic.md) | [#788](https://github.com/chrysaor/jaypay-rs/issues/788) |
| 2026-12-28 | [A restored money database lost its grants](2026-12-28-restored-money-database-lost-its-grants.md) | [#806](https://github.com/chrysaor/jaypay-rs/issues/806) |
| 2026-12-28 | [Each waiting payment added up its merchant again](2026-12-28-each-waiting-payment-added-up-its-merchant-again.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| 2026-12-28 | [A malformed scan record hid valid findings](2026-12-28-malformed-scan-record-hid-valid-findings.md) | [#1021](https://github.com/chrysaor/jaypay-rs/issues/1021) |
| 2026-12-29 | [A test dependency turned on a feature the image lacked](2026-12-29-a-test-dependency-turned-on-a-feature-the-image-lacked.md) | [#1137](https://github.com/chrysaor/jaypay-rs/pull/1137) |
| 2026-12-29 | [A failed migration kept its lock in the pool of a test](2026-12-29-a-failed-migration-kept-its-lock-in-the-pool-of-a-test.md) | [#1137](https://github.com/chrysaor/jaypay-rs/pull/1137) |
| 2026-12-29 | [An entry without lines stopped the payouts of a test](2026-12-29-an-entry-without-lines-stopped-the-payouts-of-a-test.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| 2026-12-29 | [A default of a column kept the real clock in a test](2026-12-29-a-default-of-a-column-kept-the-real-clock-in-a-test.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| 2026-12-29 | [The read of the merchants compared each payout with every other one](2026-12-29-the-read-of-the-merchants-compared-each-payout-with-every-other-one.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| 2026-12-29 | [Empty BuildKit locks can block a Smoke cache export](2026-12-29-smoke-export-locks.md) | [#396](https://github.com/chrysaor/jaypay-rs/issues/396) |
| 2026-12-29 | [The check of the change records read only the web modules](2026-12-29-the-check-of-the-change-records-read-only-the-web-modules.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| 2026-12-31 | [Unmeasured backend tests piled up in one share](2026-12-31-unmeasured-backend-tests.md) | [#1191](https://github.com/chrysaor/jaypay-rs/issues/1191) |
| 2026-12-31 | [The cases of the charts self-test replaced a schema another one copied](2026-12-31-the-cases-of-the-charts-self-test-replaced-a-schema-another-one-copied.md) | [#1196](https://github.com/chrysaor/jaypay-rs/issues/1196) |
| 2026-12-31 | [A payment whose handover was asked ended the run of the old sender](2026-12-31-a-payment-whose-handover-was-asked-ended-the-run-of-the-old-sender.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| 2026-12-31 | [The browser test looked for a label the page no longer had](2026-12-31-the-browser-test-looked-for-a-label-the-page-no-longer-had.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| 2026-12-31 | [A run without a number left a handover asked for good](2026-12-31-a-run-without-a-number-left-a-handover-asked-for-good.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| 2026-12-31 | [Image intake returned the state before the watch trigger](2026-12-31-image-intake-returned-the-state-before-the-watch-trigger.md) | [#1021](https://github.com/chrysaor/jaypay-rs/issues/1021) |
| 2026-12-31 | [The rehearsal took the first attempt for the one that paid](2026-12-31-the-rehearsal-took-the-first-attempt-for-the-one-that-paid.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| 2027-01-01 | [The ZAP scan took a sentence of the developer guide for a comment](2027-01-01-the-zap-scan-took-a-sentence-of-the-guide-for-a-comment.md) | [#1222](https://github.com/chrysaor/jaypay-rs/issues/1222) |
| 2027-01-01 | [The developer site described a checkout limit on Compose](2027-01-01-checkout-limit-on-compose.md) | [#1222](https://github.com/chrysaor/jaypay-rs/issues/1222) |
| 2027-01-01 | [Every connection copied the routes of its service](2027-01-01-every-connection-copied-the-routes.md) | [#449](https://github.com/chrysaor/jaypay-rs/issues/449) |
| 2027-01-01 | [A held merchant waited for the schedule when no other merchant was due](2027-01-01-a-held-merchant-waited-for-the-schedule.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| 2027-01-01 | [The test of a void and a transfer at once left out one order](2027-01-01-the-void-race-test-left-out-one-order.md) | [#1237](https://github.com/chrysaor/jaypay-rs/pull/1237) |
| 2027-01-01 | [The watch of the unpaid payments read every one of them into memory](2027-01-01-the-watch-read-every-unpaid-payment-into-memory.md) | [#449](https://github.com/chrysaor/jaypay-rs/issues/449) |
| 2027-01-01 | [A revoked API key opened a checkout session](2027-01-01-a-revoked-key-opened-a-session.md) | [#1241](https://github.com/chrysaor/jaypay-rs/issues/1241) |
| 2027-01-01 | [A paid out payment showed nothing left to refund](2027-01-01-a-paid-out-payment-showed-nothing-left-to-refund.md) | [#1247](https://github.com/chrysaor/jaypay-rs/issues/1247) |
| 2027-01-01 | [The rehearsal failed when one ledger won every round](2027-01-01-the-rehearsal-failed-when-one-ledger-won-every-round.md) | [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) |
| 2027-01-01 | [A missing chart index requested deletion of the applications](2027-01-01-a-missing-chart-index-requested-deletion.md) | [#194](https://github.com/chrysaor/jaypay-rs/issues/194) |
| 2027-01-01 | [Dev readiness checked the base instead of the proposed values](2027-01-01-dev-readiness-checked-the-base.md) | [#194](https://github.com/chrysaor/jaypay-rs/issues/194) |
| 2027-01-02 | [The right service name hid the wrong port](2027-01-02-the-right-service-name-hid-the-wrong-port.md) | [#194](https://github.com/chrysaor/jaypay-rs/issues/194) |
| 2027-01-02 | [The network check stopped at the Service](2027-01-02-the-network-check-stopped-at-the-service.md) | [#202](https://github.com/chrysaor/jaypay-rs/issues/202) |
| 2027-01-02 | [A duplicate alert name hid the first rule](2027-01-02-a-duplicate-alert-name-hid-the-first-rule.md) | [#939](https://github.com/chrysaor/jaypay-rs/issues/939) |
| 2027-01-02 | [Pods could start before admission rules took effect](2027-01-02-pods-could-start-before-admission.md) | [#194](https://github.com/chrysaor/jaypay-rs/issues/194) |
| 2027-01-02 | [A short registry response stopped checks for other images](2027-01-02-a-short-registry-response-stopped-checks-for-other-images.md) | [#1021](https://github.com/chrysaor/jaypay-rs/issues/1021) |
| 2027-01-02 | [Backend scope skipped the knowledge tests](2027-01-02-backend-scope-skipped-knowledge-tests.md) | [#514](https://github.com/chrysaor/jaypay-rs/issues/514) |
| 2027-01-02 | [Two replies from one source could clear an alert](2027-01-02-repeated-source.md) | [#939](https://github.com/chrysaor/jaypay-rs/issues/939) |
| 2027-01-02 | [A balance at the edge of its range kept the wrong sign](2027-01-02-a-balance-at-the-edge-of-its-range-kept-the-wrong-sign.md) | [#1285](https://github.com/chrysaor/jaypay-rs/pull/1285) |
| 2027-01-02 | [A sum that stood still was confirmed each day](2027-01-02-a-sum-that-stood-still-was-confirmed-each-day.md) | [#689](https://github.com/chrysaor/jaypay-rs/issues/689) |
| 2027-01-02 | [A second refused token ended the admin session](2027-01-02-a-second-refused-token-ended-the-admin-session.md) | [#1291](https://github.com/chrysaor/jaypay-rs/issues/1291) |
