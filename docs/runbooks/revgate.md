# Check revgate with synthetic traces

Run `make check-revgate` at the repository root with [revgate 0.6.0](https://github.com/chrysaor/revgate/releases/tag/v0.6.0) on the path, Python 3, curl, OpenSSL and a local Docker socket. Use a trusted binary. Check the Docker context before running. If both `DOCKER_CONTEXT` and `DOCKER_HOST` are set, choose one. The command can pull the two pinned images. It does not need the application, a cluster, IMBH or AWS.

The command starts a temporary ClickHouse server and the Collector with the Compose configuration. A private Docker network connects them. Only random ports on IPv4 loopback publish HTTP. The run generates fresh credentials. The Collector writes to ClickHouse. The comparison uses the read-only profile. No host logs or existing data volumes are mounted.

## Read the result

The sender posts 1,599 synthetic OTLP server spans for the fictional route `GET /example` in four runs. The run ID, revision and HTTP status are supplied by the fixture. The expected count is 200 per revision, and the candidate may add at most one percentage point of 5xx responses. Each query selects only its own run. The check verifies the counts, JSON verdict and process exit code.

| Case | Baseline 5xx / requests | Candidate 5xx / requests | Expected compare result |
| --- | --- | --- | --- |
| 0 | 0 / 200 | 0 / 200 | pass, exit 0 |
| 1 | 0 / 200 | 3 / 200 | regression, exit 1 |
| 2 | 0 / 200 | 0 / 199 | inconclusive, exit 3 |
| 3 | 4 / 200 | 4 / 200 | pass, exit 0 |

A successful check means all four cases reproduced. **It cannot authorize a rollout.** Case 3 has no relative increase, but both revisions exceed the Dev error ceiling of 1%. Stop there. An unhealthy baseline is unsafe to restore automatically. See [the absolute ceiling proposal](https://github.com/chrysaor/revgate/issues/85).

## If the check fails

Check the binary version, available Docker memory and port binding first. Allow the Collector to flush its queue. Missing or partial evidence must hold a rollout. Do not reduce the sample floor to recover a pass. If cleanup fails, inspect only the resources with the printed `jaypay.rehearsal` label on the original daemon. After a process or daemon crash, check the labels on containers and networks named `jaypay-revgate-*` and confirm the exact run before removing anything. Other sessions can run at the same time.

## Before a Dev rollout

Check that the actual application emits the expected revision, namespace, deployment, route, status and a trusted test run ID. Match both revisions to their image digests. Verify the expected requests independently of traces. Never count retries as separate payments. Stop on a confirmed duplicate debit or unexplained discrepancy. Hold until the ledger and bank agree and the saga backlog has been checked. A traffic reversal cannot reverse a debit or a schema change. [Issue 32](https://github.com/chrysaor/jaypay-rs/issues/32) tracks cluster validation and [issue 788](https://github.com/chrysaor/jaypay-rs/issues/788) tracks the separate service objectives.
