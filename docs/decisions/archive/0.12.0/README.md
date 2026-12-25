# Rust decisions for 0.12.0

[All decisions](../../README.md#archive) · [Release notes](../../../../CHANGELOG.md#0120---2026-12-04)

| # | Decision | Release | Status | Evidence |
| --- | --- | --- | --- | --- |
| [0025](0025-a-service-waits-30-seconds-for-its-database-at-the-start.md) | A service waits 30 seconds for its database at the start | 0.12.0 | superseded by 0039 | [#106](https://github.com/chrysaor/jaypay-rs/issues/106) |
| [0026](0026-readiness-follows-postgresql-and-liveness-does-not.md) | Readiness follows PostgreSQL and liveness does not | 0.12.0 | accepted | [#73](https://github.com/chrysaor/jaypay-rs/issues/73) |
| [0027](0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md) | Terraform state lives in S3, and the environments in their own repository | 0.12.0 | accepted | [#82](https://github.com/chrysaor/jaypay-rs/issues/82) |
| [0028](0028-the-staff-makes-a-member-corporate.md) | The staff makes a member corporate | 0.12.0 | accepted | [#125](https://github.com/chrysaor/jaypay-rs/issues/125) |
| [0029](0029-membership-service-waits-30-seconds-for-the-key-in-vault.md) | membership-service waits 30 seconds for the key in Vault | 0.12.0 | superseded by 0039 | [#126](https://github.com/chrysaor/jaypay-rs/issues/126) |
| [0030](0030-time-replaces-chrono-in-our-code-and-rskafka-keeps-it.md) | time replaces chrono in our code, and rskafka keeps it | 0.12.0 | accepted | [#101](https://github.com/chrysaor/jaypay-rs/issues/101) |
| [0031](0031-a-traffic-generator-runs-in-every-environment-but-production.md) | A traffic generator runs in every environment but production | 0.12.0 | accepted | [#117](https://github.com/chrysaor/jaypay-rs/issues/117) |
| [0032](0032-the-collector-collects-the-logs-of-the-dependency-components.md) | The Collector collects the logs of the dependency components | 0.12.0 | accepted | [#141](https://github.com/chrysaor/jaypay-rs/issues/141) |
| [0033](0033-every-environment-logs-at-info.md) | Every environment logs at INFO, and one service is lowered through its values | 0.12.0 | accepted | [#143](https://github.com/chrysaor/jaypay-rs/issues/143) |
