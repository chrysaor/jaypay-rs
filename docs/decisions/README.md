# Decisions

Browse the [Rust releases](#archive) or the [legacy Java decisions](archive/legacy/README.md). Each project has its own decision numbers. Use the [record format](#format) for a new decision.

## Index

Unreleased decisions stay here until their release ships. The release column names the target version.

| # | Decision | Release | Status | Evidence |
| --- | --- | --- | --- | --- |
| [0198](0198-the-administrator-holds-the-owner-of-money-only-for-the-run-of-the-bootstrap.md) | The administrator holds the owner of money only for the run of the bootstrap | 0.22.0 | accepted | [#804](https://github.com/chrysaor/jaypay-rs/issues/804) |
| [0199](0199-ci-runs-the-tests-of-money-service-in-four-shares-balanced-by-measured-time.md) | CI runs the tests of money-service in four shares balanced by measured time | 0.22.0 | accepted | [#797](https://github.com/chrysaor/jaypay-rs/issues/797) |
| [0200](0200-cash-reconciliation-allocates-each-movement-once.md) | Cash reconciliation allocates each movement once | 0.22.0 | proposed | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| [0201](0201-cash-matching-checks-the-expected-bank-statements.md) | Cash matching checks the expected bank statements | 0.22.0 | proposed | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| [0202](0202-archive-decisions-by-release.md) | Archive decisions by release | 0.22.0 (unreleased) | accepted | [#825](https://github.com/chrysaor/jaypay-rs/issues/825) |
| [0203](0203-payout-reservations-share-a-durable-budget.md) | Payout reservations share a durable budget | 0.22.0 | accepted | [#732](https://github.com/chrysaor/jaypay-rs/issues/732) |
| [0204](0204-banking-keeps-the-first-payout-attempt.md) | Banking keeps the first payout attempt | 0.22.0 | accepted | [#731](https://github.com/chrysaor/jaypay-rs/issues/731) |
| [0205](0205-the-rules-for-agents-state-the-outcome-and-the-limits.md) | The rules for agents state the outcome and the limits | 0.22.0 (unreleased) | accepted | [#867](https://github.com/chrysaor/jaypay-rs/issues/867) |
| [0206](0206-recover-a-prepared-payout-without-repeating-permission-to-send.md) | Recover a prepared payout without repeating permission to send | 0.22.0 (unreleased) | accepted | [#731](https://github.com/chrysaor/jaypay-rs/issues/731), [#732](https://github.com/chrysaor/jaypay-rs/issues/732) |
| [0207](0207-a-reader-without-an-offset-starts-at-the-earliest-record-and-tells-what-kafka-removed.md) | A reader without an offset starts at the earliest record and tells what Kafka removed | 0.22.0 (unreleased) | accepted | [#837](https://github.com/chrysaor/jaypay-rs/issues/837) |
| [0208](0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md) | A top-up is compared with the ledger only when it did not move between two reads | 0.22.0 (unreleased) | accepted | [#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| [0209](0209-a-pass-over-the-top-ups-goes-on-across-instances-and-a-finding-is-cleared-only-when-seen-mended.md) | A pass over the top-ups goes on across instances, and a finding is cleared only when seen mended | 0.22.0 (unreleased) | accepted | [#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| [0210](0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md) | A new database starts with the payout control enforced and payment-service adopts it once | 0.22.0 (unreleased) | accepted | [#748](https://github.com/chrysaor/jaypay-rs/issues/748) |
| [0211](0211-payment-service-does-not-start-on-payout-stops-that-were-not-handed-over.md) | payment-service does not start on payout stops that were not handed over | 0.22.0 (unreleased) | accepted | [#748](https://github.com/chrysaor/jaypay-rs/issues/748) |
| [0212](0212-a-finding-is-accepted-as-it-is-shown-and-counts-again-once-it-shows-something-else.md) | A finding is accepted as it is shown, and counts again once it shows something else | 0.22.0 (unreleased) | accepted | [#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| [0213](0213-payment-service-starts-a-payout-only-by-the-payout-control-of-money-service.md) | payment-service starts a payout only by the payout control of money-service | 0.22.0 (unreleased) | accepted | [#748](https://github.com/chrysaor/jaypay-rs/issues/748) |
| [0214](0214-payment-service-sends-a-refund-only-by-the-ledger-and-does-not-start-on-a-database-that-was-not-turned-to-it.md) | payment-service sends a refund only by the ledger and does not start on a database that was not turned to it | 0.22.0 (unreleased) | accepted | [#748](https://github.com/chrysaor/jaypay-rs/issues/748) |
| [0215](0215-the-check-of-the-payments-reads-what-is-new-and-a-pass-speaks-only-for-what-it-read.md) | The check of the payments reads what is new, and a pass speaks only for what it read | 0.22.0 (unreleased) | accepted | [#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| [0216](0216-a-place-in-the-journal-is-given-up-for-good-and-an-entry-without-a-payment-is-asked-for-again.md) | A place in the journal is given up for good, and an entry without a payment is asked for again | 0.22.0 (unreleased) | accepted | [#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| [0217](0217-money-service-records-no-payout-while-its-payout-control-is-not-enforced.md) | money-service records no payout while its payout control is not enforced | 0.22.0 (unreleased) | accepted | [#748](https://github.com/chrysaor/jaypay-rs/issues/748) |
| [0218](0218-the-refunds-are-checked-by-the-pass-over-the-payments-and-a-phase-clears-only-what-it-judged.md) | The refunds are checked by the pass over the payments, and a phase clears only what it judged | 0.22.0 (unreleased) | accepted | [#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| [0219](0219-a-refund-is-closed-only-after-the-ledger-made-it-void.md) | A refund is closed only after the ledger made it void | 0.22.0 (unreleased) | accepted | [#913](https://github.com/chrysaor/jaypay-rs/issues/913) |
| [0220](0220-the-list-of-the-bank-is-kept-apart-and-an-answer-that-contradicts-it-replaces-nothing.md) | The list of the bank is kept apart, and an answer that contradicts it replaces nothing | 0.22.0 (unreleased) | accepted | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| [0221](0221-the-matching-starts-at-a-compared-close-and-stops-at-the-first-day-it-cannot-verify.md) | The matching starts at a compared close and stops at the first day it cannot verify | 0.22.0 (unreleased) | accepted, in part replaced by [0224](0224-a-day-the-pass-cannot-verify-holds-only-itself.md) | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| [0222](0222-an-entry-is-matched-only-by-the-request-its-family-names-and-the-rest-stays-open.md) | An entry is matched only by the request its family names, and the rest stays open | 0.22.0 (unreleased) | accepted | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| [0223](0223-two-items-the-bank-has-no-other-side-of-are-closed-by-the-records-of-their-business.md) | Two items the bank has no other side of are closed by the records of their business | 0.22.0 (unreleased) | accepted | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| [0224](0224-a-day-the-pass-cannot-verify-holds-only-itself.md) | A day the pass cannot verify holds only itself | 0.22.0 (unreleased) | accepted | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| [0225](0225-banking-retries-only-the-payout-receipt.md) | Banking retries only the payout receipt | 0.22.0 (unreleased) | proposed | [#731](https://github.com/chrysaor/jaypay-rs/issues/731) |
| [0226](0226-banking-reports-conflicting-payout-evidence-to-the-ledger.md) | Banking reports conflicting payout evidence to the ledger | 0.22.0 (unreleased) | proposed | [#732](https://github.com/chrysaor/jaypay-rs/issues/732) |
| [0227](0227-each-day-of-the-matching-has-a-result-that-is-added-to-and-never-changed.md) | Each day of the matching has a result that is added to and never changed | 0.22.0 (unreleased) | accepted | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| [0228](0228-bankings-first-dispatch-grant-keeps-the-original-control-version.md) | Banking's first dispatch grant keeps the original control version | 0.22.0 (unreleased) | proposed | [#731](https://github.com/chrysaor/jaypay-rs/issues/731) |
| [0229](0229-agent-guides-in-three-languages.md) | Agent guides in three languages | 0.22.0 (unreleased) | accepted | [#953](https://github.com/chrysaor/jaypay-rs/issues/953) |
| [0230](0230-a-reserved-payout-is-matched-only-with-the-line-its-receipt-names.md) | A reserved payout is matched only with the line its receipt names | 0.22.0 (unreleased) | accepted | [#687](https://github.com/chrysaor/jaypay-rs/issues/687) |
| [0231](0231-one-alert-for-each-thing-a-person-does-about-the-bank-balance.md) | One alert for each thing a person does about the bank balance | 0.22.0 (unreleased) | accepted | [#939](https://github.com/chrysaor/jaypay-rs/issues/939) |
| [0232](0232-each-agent-has-its-own-package.md) | Each agent has its own package | 0.22.0 (unreleased) | accepted | [#953](https://github.com/chrysaor/jaypay-rs/issues/953) |
| [0233](0233-a-new-database-starts-with-the-old-top-ups-retired-and-money-service-does-not-start-on-one-that-is-not.md) | A new database starts with the old top-ups retired, and money-service does not start on one that is not | 0.22.0 (unreleased) | accepted | [#831](https://github.com/chrysaor/jaypay-rs/issues/831) |
| [0234](0234-wallet-service-keeps-the-retirement-money-service-names-once-and-neither-copies-nor-compares-the-old-top-ups.md) | wallet-service keeps the retirement money-service names once, and neither copies nor compares the old top-ups | 0.22.0 (unreleased) | accepted | [#831](https://github.com/chrysaor/jaypay-rs/issues/831) |
| [0235](0235-a-wallet-faq-is-reviewed-for-one-commit-in-one-local-session.md) | A wallet FAQ is reviewed for one commit in one local session | 0.22.0 (unreleased) | proposed | [#953](https://github.com/chrysaor/jaypay-rs/issues/953) |
| [0236](0236-payment-service-names-the-order-of-a-payment-in-its-insert-and-the-trigger-stays-one-more-release.md) | payment-service names the order of a payment in its insert, and the trigger stays one more release | 0.22.0 (unreleased) | accepted | [#831](https://github.com/chrysaor/jaypay-rs/issues/831) |
| [0237](0237-money-service-drops-the-route-on-which-a-caller-chose-the-side-of-a-refund.md) | money-service drops the route on which a caller chose the side of a refund | 0.22.0 (unreleased) | accepted | [#748](https://github.com/chrysaor/jaypay-rs/issues/748) |
| [0238](0238-one-grant-for-one-simulated-payout.md) | One grant for one simulated payout | 0.22.0 (unreleased) | accepted | [#731](https://github.com/chrysaor/jaypay-rs/issues/731) |
| [0239](0239-money-service-loses-the-saga-of-its-old-top-ups-and-keeps-two-reads-and-the-tables-until-0-23-0.md) | money-service loses the saga of its old top-ups and keeps two reads and the tables until 0.23.0 | 0.22.0 (unreleased) | accepted | [#831](https://github.com/chrysaor/jaypay-rs/issues/831) |
| [0240](0240-the-tests-of-payment-service-run-in-two-shares.md) | The tests of payment-service run in two shares | 0.22.0 (unreleased) | accepted | [#797](https://github.com/chrysaor/jaypay-rs/issues/797) |
| [0242](0242-a-new-incarnation-of-the-payout-control-is-adopted-by-a-request-under-a-stop-of-every-payout.md) | A new incarnation of the payout control is adopted by a request under a stop of every payout | 0.22.0 (unreleased) | accepted | [#748](https://github.com/chrysaor/jaypay-rs/issues/748) |
| [0245](0245-release-unresolved-usage-on-a-proven-cancellation.md) | Release unresolved usage on a proven cancellation | 0.23.0 (unreleased) | accepted | [#995](https://github.com/chrysaor/jaypay-rs/issues/995) |
| [0188](0188-release-candidates-use-the-gate-of-the-same-push.md) | Release candidates use the gate of the same push | 0.24.0 | open | [#396](https://github.com/chrysaor/jaypay-rs/issues/396) |

## Archive

### Rust releases

| Release | Released | Records |
| --- | --- | ---: |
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

Move the records for the released version to `archive/X.Y.Z/` with their index rows. Keep each number, filename, status and evidence. Update relative links in the records and all incoming links, including translated views. Add the release to the table above and run `make verify STEPS=docs`. The limit of 100 records in this folder still applies. See [decision 0202](0202-archive-decisions-by-release.md).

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
| Release | The release the decision went into, as `X.Y.Z`. For a new decision on `develop`, use `X.Y.Z (unreleased)` in the record and its row until release |
| Status | `accepted`, `proposed`, `superseded by NNNN`, or `open` |
| Context | The situation and the problem, with the evidence |
| Options | The options that were on the table. Say so when only one was recorded |
| Decision | What was chosen and how it works now |
| What we gave up | The costs, limits and leftovers the choice accepted |
| When to decide again | The event or the open issue that would reopen it |
| Links | The issues and PRs |

Keep it to one page. Leave out secrets, account values and request examples that would work as an attack.
