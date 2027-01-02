# Decisions

Browse the [Rust releases](#archive) or the [legacy Java decisions](archive/legacy/README.md). Each project has its own decision numbers. Use the [record format](#format) for a new decision.

## Index

Unreleased decisions stay here until their release ships. The release column names the target version.

| # | Decision | Release | Status | Evidence |
| --- | --- | --- | --- | --- |
| [0343](0343-alert-areas.md) | Staff see each alert in one area and retain the checks behind it | 0.24.0 (unreleased) | accepted | [#939](https://github.com/chrysaor/jaypay-rs/issues/939) |
| [0342](0342-the-ledger-is-verified-from-a-kept-sum-and-what-came-in-since-and-each-day-is-sealed-once.md) | The ledger is verified from a kept sum and what came in since, and each day is sealed once | 0.24.0 (unreleased) | accepted | [#689](https://github.com/chrysaor/jaypay-rs/issues/689) |
| [0341](0341-agent-boundary.md) | Compare read-only engines inside an independent Rust workspace | 0.24.0 (unreleased) | accepted | [#514](https://github.com/chrysaor/jaypay-rs/issues/514) |
| [0340](0340-a-hold-of-0-23-0-ends-where-a-round-opens-and-a-reading-that-did-not-end-takes-no-lock-of-the-control.md) | A hold of 0.23.0 ends where a round opens, and a reading that did not end takes no lock of the control | 0.24.0 (unreleased) | accepted | [#1262](https://github.com/chrysaor/jaypay-rs/issues/1262) |
| [0339](0339-a-round-opens-at-the-end-of-a-clean-reading-less-what-the-reading-saw-and-nothing-holds-the-payouts-while-it-reads.md) | A round opens at the end of a clean reading, less what the reading saw, and nothing holds the payouts while it reads | 0.24.0 (unreleased) | accepted | [#1262](https://github.com/chrysaor/jaypay-rs/issues/1262) |
| [0338](0338-an-open-finding-about-a-payout-stops-the-payouts-of-its-merchant-from-the-next-run.md) | An open finding about a payout stops the payouts of its merchant from the next run | 0.24.0 (unreleased) | accepted | [#735](https://github.com/chrysaor/jaypay-rs/issues/735) |
| [0337](0337-the-payment-row-decides-whether-a-close-is-pending.md) | The payment row decides whether a close is pending, and a payment paid despite it waits for a person | 0.24.0 (unreleased) | accepted | [#666](https://github.com/chrysaor/jaypay-rs/issues/666), [#669](https://github.com/chrysaor/jaypay-rs/issues/669) |
| [0336](0336-one-setting-says-which-process-pays-the-merchants-until-it-was-measured.md) | One setting says which process pays the merchants until it was measured | 0.24.0 (unreleased) | accepted | [#483](https://github.com/chrysaor/jaypay-rs/issues/483) |
| [0335](0335-one-person-changes-the-largest-batch-of-one-merchant-up-to-an-amount-two-people-set.md) | One person changes the largest batch of one merchant, up to an amount two people set | 0.24.0 (unreleased) | accepted | [#1231](https://github.com/chrysaor/jaypay-rs/issues/1231) |
| [0334](0334-each-table-of-payment-service-has-one-boundary-that-writes-it-and-a-test-reads-the-sql.md) | Each table of payment-service has one boundary that writes it, and a test reads the SQL | 0.24.0 (unreleased) | accepted | [#483](https://github.com/chrysaor/jaypay-rs/issues/483) |
| [0333](0333-the-proof-of-old-obligations-and-the-refund-without-a-wallet-are-removed.md) | The proof of old obligations and the refund without a wallet are removed, and each migration refuses a database that still needs them | 0.24.0 (unreleased) | accepted | [#963](https://github.com/chrysaor/jaypay-rs/issues/963) |
| [0332](0332-a-payment-keeps-its-method-and-its-currency-and-only-the-wallet-takes-the-money-of-the-customer.md) | A payment keeps its method and its currency, and only the wallet takes the money of the customer | 0.24.0 (unreleased) | accepted | [#291](https://github.com/chrysaor/jaypay-rs/issues/291) |
| [0331](0331-the-payment-of-the-customer-and-the-payout-of-the-merchant-are-read-apart.md) | The payment of the customer and the payout of the merchant are read apart | 0.24.0 (unreleased) | accepted | [#291](https://github.com/chrysaor/jaypay-rs/issues/291) |
| [0330](0330-membership-reads-one-named-key-at-startup.md) | Membership reads one named key at startup | 0.24.0 (unreleased) | accepted | [#1232](https://github.com/chrysaor/jaypay-rs/issues/1232) |
| [0329](0329-money-service-reads-no-table-of-the-payouts-of-one-payment-and-refuses-a-database-where-one-still-decides.md) | money-service reads no table of the payouts of one payment and refuses a database where one still decides | 0.24.0 (unreleased) | accepted | [#963](https://github.com/chrysaor/jaypay-rs/issues/963) |
| [0328](0328-payment-service-checks-the-old-payouts-once-in-a-migration-and-refuses-a-database-that-skipped-0-23-0-before-it-migrates.md) | payment-service checks the old payouts once in a migration, and refuses a database that skipped 0.23.0 before it migrates | 0.24.0 (unreleased) | accepted | [#963](https://github.com/chrysaor/jaypay-rs/issues/963) |
| [0327](0327-the-old-tables-go-in-two-releases-and-each-drop-refuses-a-database-with-open-work.md) | The old tables go in two releases, and each drop refuses a database with open work | 0.24.0 (unreleased) | accepted | [#963](https://github.com/chrysaor/jaypay-rs/issues/963) |
| [0326](0326-membership-verifies-the-injected-key-before-starting.md) | Membership verifies the injected key before starting | 0.24.0 (unreleased) | proposed | [#1232](https://github.com/chrysaor/jaypay-rs/issues/1232) |
| [0293](0293-main-smoke-can-reuse-verified-build-dependencies.md) | Main Smoke can reuse verified build dependencies | 0.24.0 (unreleased) | accepted | [#396](https://github.com/chrysaor/jaypay-rs/issues/396) |
| [0292](0292-settlement-verifies-external-postgresql-over-tls.md) | Settlement verifies external PostgreSQL over TLS | 0.24.0 (unreleased) | accepted | [#194](https://github.com/chrysaor/jaypay-rs/issues/194) |
| [0273](0273-rehearse-oci-chart-rendering-locally.md) | Rehearse OCI chart rendering locally | 0.24.0 (unreleased) | accepted | [#194](https://github.com/chrysaor/jaypay-rs/issues/194) |
| [0188](0188-release-candidates-use-the-gate-of-the-same-push.md) | Release candidates use the gate of the same push | 0.24.0 | open | [#396](https://github.com/chrysaor/jaypay-rs/issues/396) |

## Archive

### Rust releases

| Release | Released | Records |
| --- | --- | ---: |
| [0.23.0](archive/0.23.0/README.md) | 2027-01-01 | 81 |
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
