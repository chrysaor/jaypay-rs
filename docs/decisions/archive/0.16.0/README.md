# Rust decisions for 0.16.0

[All decisions](../../README.md#archive) · [Release notes](../../../../CHANGELOG.md#0160---2026-12-09)

| # | Decision | Release | Status | Evidence |
| --- | --- | --- | --- | --- |
| [0087](0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) | money-service becomes the ledger, the top-up flow leaves it, and the journal is the authority | 0.16.0 | accepted | [#291](https://github.com/chrysaor/jaypay-rs/issues/291) |
| [0101](0101-tls-runs-on-aws-lc-rs-instead-of-ring.md) | TLS runs on aws-lc-rs instead of ring | 0.16.0 | accepted | [#402](https://github.com/chrysaor/jaypay-rs/issues/402) |
| [0102](0102-a-nat-gateway-in-each-zone.md) | A NAT gateway in each zone | 0.16.0 | accepted | [#411](https://github.com/chrysaor/jaypay-rs/issues/411) |
| [0103](0103-terraform-docs-writes-the-inputs-and-outputs-of-each-module.md) | terraform-docs writes the inputs and outputs of each module, and the gate fails for a missing description | 0.16.0 | accepted | [#408](https://github.com/chrysaor/jaypay-rs/issues/408) |
| [0104](0104-a-top-up-without-an-address-waits-in-a-table-of-money-query-service.md) | A top-up without an address waits in a table of money-query-service | 0.16.0 | accepted | [#415](https://github.com/chrysaor/jaypay-rs/issues/415) |
| [0105](0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) | CI runs the self-test when the checks can change, and the backend tests in three jobs | 0.16.0 | accepted | [#418](https://github.com/chrysaor/jaypay-rs/issues/418) |
| [0106](0106-a-reader-parks-a-record-it-does-not-take-in-a-table-of-its-own-database.md) | A reader parks a record it does not take in a table of its own database | 0.16.0 | accepted | [#221](https://github.com/chrysaor/jaypay-rs/issues/221) |
| [0107](0107-the-broker-names-how-long-it-keeps-a-record-and-a-check-compares-it-with-the-inbox.md) | The broker names how long it keeps a record, and a check compares it with the inbox | 0.16.0 | accepted | [#414](https://github.com/chrysaor/jaypay-rs/issues/414) |
| [0108](0108-every-event-has-one-envelope-with-a-version-and-readers-learn-it-a-release-before-producers-write-it.md) | Every event has one envelope with a version, and readers learn it a release before producers write it | 0.16.0 | accepted | [#413](https://github.com/chrysaor/jaypay-rs/issues/413) |
| [0109](0109-the-schemas-of-the-events-are-files-in-the-repository-and-no-registry-server-runs.md) | The schemas of the events are files in the repository, and no registry server runs | 0.16.0 | accepted | [#416](https://github.com/chrysaor/jaypay-rs/issues/416) |
