# Decisions

One file for each decision that shaped the Rust version of JayPay: the situation, the options, the choice, what it cost, and the release it was made for. The code shows what was built. These records say why. The decisions of the Java version up to 0.9.0 are in [its records](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md), and a record here links one of them by its full URL.

## Archive

This folder holds the recent records, 100 at most, and `make verify STEPS=docs` fails above that, decision [0159](0159-the-gate-fails-when-the-folder-of-the-recent-decisions-holds-more-than-100-records.md). The PR that would add the 101st moves the 50 oldest to `archive/NNNN-MMMM/`, named after the first and the last number it holds, with a `README.md` that carries their rows of the index. A moved record keeps its number, its name and its text, and every link to it in the repository changes to the new path in the same PR.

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

This table holds the recent records. The older ones are in [archive/0001-0050](archive/0001-0050/README.md) and [archive/0051-0100](archive/0051-0100/README.md).

| # | Decision | Release | Status | Evidence |
| --- | --- | --- | --- | --- |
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
| [0153](0153-ci-caches-the-cargo-build-and-runs-the-backend-tests-in-four-jobs.md) | CI caches the Cargo build and runs the backend tests in four jobs | 0.20.0 | accepted | [#606](https://github.com/chrysaor/jaypay-rs/issues/606) |
| [0154](0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md) | Kyverno checks the provenance of the images of this repository at admission | 0.20.0 | accepted | [#588](https://github.com/chrysaor/jaypay-rs/issues/588) |
| [0155](0155-a-large-feature-or-a-change-of-the-architecture-is-validated-in-three-steps-and-the-owner-confirms-it-before-the-merge.md) | A large feature or a change of the architecture is validated in three steps and the owner confirms it before the merge | 0.20.0 | accepted | [#609](https://github.com/chrysaor/jaypay-rs/issues/609) |
| [0156](0156-the-report-by-domain-names-the-domain-of-an-entry-by-its-key-and-then-by-its-accounts.md) | The report by domain names the domain of an entry by its key and then by its accounts | 0.20.0 | accepted | [#583](https://github.com/chrysaor/jaypay-rs/issues/583) |
| [0157](0157-the-public-ids-are-four-types-of-the-crate-jaypay-id-in-backend-libs-id.md) | The public ids are four types of the crate jaypay-id in backend/libs/id | 0.20.0 | accepted | [#557](https://github.com/chrysaor/jaypay-rs/issues/557) |
| [0158](0158-a-pending-close-of-a-payment-is-the-time-it-was-asked-on-the-payment.md) | A pending close of a payment is the time it was asked, on the payment | 0.20.0 | accepted | [#666](https://github.com/chrysaor/jaypay-rs/issues/666) |
| [0159](0159-the-gate-fails-when-the-folder-of-the-recent-decisions-holds-more-than-100-records.md) | The gate fails when the folder of the recent decisions holds more than 100 records | 0.20.0 | accepted | [#667](https://github.com/chrysaor/jaypay-rs/issues/667) |
| [0160](0160-the-public-id-columns-come-without-an-index-until-a-read-by-public-id-needs-one.md) | The public id columns come without an index until a read by public id needs one | 0.20.0 | accepted | [#557](https://github.com/chrysaor/jaypay-rs/issues/557) |
| [0162](0162-the-comparison-of-the-bank-balance-keeps-a-checkpoint-by-transaction-id-and-a-second-query-verifies-it.md) | The comparison of the bank balance keeps a checkpoint by transaction id, and a second query verifies it | 0.20.0 | accepted | [#679](https://github.com/chrysaor/jaypay-rs/issues/679) |
| [0163](0163-a-reconciliation-of-the-ledger-is-a-kept-run-that-one-instance-claims-for-each-minute.md) | A reconciliation of the ledger is a kept run that one instance claims for each minute | 0.20.0 | accepted | [#686](https://github.com/chrysaor/jaypay-rs/issues/686) |
| [0164](0164-the-reconciliation-of-the-ledger-checks-each-currency-by-itself-and-every-account-type-states-its-control.md) | The reconciliation of the ledger checks each currency by itself, and every account type states its control | 0.20.0 | accepted | [#686](https://github.com/chrysaor/jaypay-rs/issues/686) |
| [0165](0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md) | The environment repository refuses a pod that breaks a pod rule, and this repository warns | 0.20.0 | accepted | [#386](https://github.com/chrysaor/jaypay-rs/issues/386) |
| [0166](0166-a-settlement-run-skips-a-merchant-whose-account-is-not-answered-and-goes-on.md) | A settlement run skips a merchant whose account is not answered and goes on | 0.20.0 | accepted | [#547](https://github.com/chrysaor/jaypay-rs/issues/547) |
| [0167](0167-the-memory-check-of-postgresql-in-the-smoke-leaves-out-the-cache-of-its-files.md) | The memory check of PostgreSQL in the smoke leaves out the cache of its files | 0.20.0 | accepted | [#547](https://github.com/chrysaor/jaypay-rs/issues/547) |
| [0168](0168-the-gateway-sends-the-top-up-routes-to-wallet-service-and-money-service-starts-no-new-top-up.md) | The gateway sends the top-up routes to wallet-service, and money-service starts no new top-up | 0.20.0 | accepted | [#572](https://github.com/chrysaor/jaypay-rs/issues/572) |
| [0169](0169-a-review-of-a-top-up-is-settled-by-what-the-bank-said-and-money-service-finishes-the-reviews-it-holds.md) | A review of a top-up is settled by what the bank said, and money-service finishes the reviews it holds | 0.20.0 | accepted | [#572](https://github.com/chrysaor/jaypay-rs/issues/572) |
| [0170](0170-money-service-retires-its-old-top-ups-once-under-a-record-and-wallet-service-certifies-its-copy-against-it.md) | money-service retires its old top-ups once under a record, and wallet-service certifies its copy against it | 0.20.0 | accepted | [#572](https://github.com/chrysaor/jaypay-rs/issues/572) |
| [0171](0171-a-reconciliation-of-the-ledger-names-the-scope-of-what-differs.md) | A reconciliation of the ledger names the scope of what differs | 0.21.0 | accepted | [#686](https://github.com/chrysaor/jaypay-rs/issues/686) |
| [0172](0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md) | money-service permits a payout twice, and a payout the bank did not answer for is not sent again | 0.21.0 | accepted | [#727](https://github.com/chrysaor/jaypay-rs/issues/727) |
| [0173](0173-a-payout-a-person-closed-without-the-bank-waits-for-the-bank-and-only-the-run-that-may-pay-sends.md) | A payout a person closed without the bank waits for the bank, and only the run that may pay sends | 0.21.0 | accepted | [#728](https://github.com/chrysaor/jaypay-rs/issues/728) |
| [0174](0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) | A new payout entry reads one control row, and a block of the payouts has one cause | 0.21.0 | accepted | [#729](https://github.com/chrysaor/jaypay-rs/issues/729) |
| [0175](0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md) | The stops of the payouts are handed to money-service once, and never back | 0.21.0 | accepted | [#729](https://github.com/chrysaor/jaypay-rs/issues/729) |
| [0176](0176-a-payout-is-asked-by-the-generation-of-its-quote.md) | A payout is asked by the generation of its quote | 0.21.0 | accepted | [#730](https://github.com/chrysaor/jaypay-rs/issues/730) |
| [0177](0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md) | The ledger decides whether a refund is before or after the payout, behind a switch that is turned on once | 0.21.0 | accepted | [#730](https://github.com/chrysaor/jaypay-rs/issues/730) |
| [0178](0178-ci-runs-the-tests-of-money-service-in-two-halves.md) | CI runs the tests of money-service in two halves | 0.21.0 | accepted | [#752](https://github.com/chrysaor/jaypay-rs/issues/752) |
| [0179](0179-an-adjustment-request-is-one-row-decided-once-and-its-state-is-read-from-the-ledger.md) | An adjustment request is one row, decided once, and its state is read from the ledger | 0.21.0 | accepted | [#718](https://github.com/chrysaor/jaypay-rs/issues/718) |
| [0180](0180-money-service-takes-the-wallet-before-the-balance-rows-and-the-balance-rows-in-one-order.md) | money-service takes the wallet before the balance rows, and the balance rows in one order | 0.21.0 | accepted | [#680](https://github.com/chrysaor/jaypay-rs/issues/680) |
| [0181](0181-every-ledger-row-carries-the-id-of-the-transaction-that-posted-it.md) | Every ledger row carries the id of the transaction that posted it | 0.21.0 | accepted | [#679](https://github.com/chrysaor/jaypay-rs/issues/679) |
| [0182](0182-the-comparison-of-the-bank-balance-keeps-a-checkpoint-of-finished-transaction-ids-beside-its-sums.md) | The comparison of the bank balance keeps a checkpoint of finished transaction ids beside its sums | 0.21.0 | accepted | [#679](https://github.com/chrysaor/jaypay-rs/issues/679) |
| [0183](0183-the-checkpoint-of-the-bank-balance-is-verified-at-its-own-boundary-and-lines-added-later-are-findings.md) | The checkpoint of the bank balance is verified at its own boundary, and lines added later are findings | 0.21.0 | accepted | [#679](https://github.com/chrysaor/jaypay-rs/issues/679) |
| [0184](0184-a-completed-day-of-the-bank-balance-is-bound-to-its-observation-and-a-fence-stops-the-releases-before.md) | A completed day of the bank balance is bound to its observation, and a fence stops the releases before | 0.21.0 | accepted | [#679](https://github.com/chrysaor/jaypay-rs/issues/679) |
| [0185](0185-a-late-entry-of-a-completed-day-of-the-bank-balance-is-looked-for-at-each-completion-and-revises-the-day-in-rows-of-its-own.md) | A late entry of a completed day of the bank balance is looked for at each completion and revises the day in rows of its own | 0.21.0 | accepted | [#679](https://github.com/chrysaor/jaypay-rs/issues/679) |
| [0186](0186-a-quarantined-checkpoint-of-the-bank-balance-is-repaired-from-its-earliest-wrong-step-and-its-state-keeps-facts.md) | A quarantined checkpoint of the bank balance is repaired from its earliest wrong step, and its state keeps facts | 0.21.0 | accepted | [#679](https://github.com/chrysaor/jaypay-rs/issues/679) |
| [0187](0187-a-person-takes-each-step-on-the-checkpoint-of-the-bank-balance-once-under-its-lock-and-the-revision-they-read.md) | A person takes each step on the checkpoint of the bank balance once, under its lock and the revision they read |
| [0188](0188-release-candidates-use-the-gate-of-the-same-push.md) | Release candidates use the gate of the same push | 0.24.0 | open | [#396](https://github.com/chrysaor/jaypay-rs/issues/396) |
| [0189](0189-the-steps-on-the-checkpoint-of-the-bank-balance-are-granted-by-the-roles-of-the-admin-console.md) | The steps on the checkpoint of the bank balance are granted by the roles of the admin console | 0.21.0 | accepted | [#679](https://github.com/chrysaor/jaypay-rs/issues/679) |
| [0190](0190-kind-runs-the-platform-with-one-application-environment.md) | Kind runs the platform with one application environment | 0.21.0 | accepted | [#194](https://github.com/chrysaor/jaypay-rs/issues/194) |
| [0191](0191-a-transaction-runs-for-five-minutes-at-most.md) | A transaction runs for five minutes at most | 0.21.0 | accepted | [#679](https://github.com/chrysaor/jaypay-rs/issues/679) |
| [0192](0192-release-build-jobs-have-read-only-access.md) | Release build jobs have read-only access | 0.21.0 | open | [#20](https://github.com/chrysaor/jaypay-rs/issues/20) |
| [0193](0193-dev-rehearsal-and-production-rollout-use-separate-thresholds.md) | Dev rehearsal and production rollout use separate thresholds | 0.21.0 | open | [#788](https://github.com/chrysaor/jaypay-rs/issues/788) |
| [0194](0194-money-service-signs-in-with-a-role-that-owns-nothing.md) | money-service signs in with a role that owns nothing | 0.21.0 | accepted | [#679](https://github.com/chrysaor/jaypay-rs/issues/679) |
| [0195](0195-the-grants-of-money-service-live-in-its-migrations-and-a-test-holds-their-list.md) | The grants of money-service live in its migrations and a test holds their list | 0.21.0 | accepted | [#679](https://github.com/chrysaor/jaypay-rs/issues/679) |
| [0196](0196-dev-payment-pods-have-a-separate-metrics-job.md) | Dev payment Pods have a separate metrics job | 0.21.0 | open | [#788](https://github.com/chrysaor/jaypay-rs/issues/788) |
