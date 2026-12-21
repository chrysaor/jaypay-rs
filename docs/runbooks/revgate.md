# Check revgate with synthetic traces and counter snapshots

Run `make check-revgate` at the repository root with [revgate 0.7.0](https://github.com/chrysaor/revgate/releases/tag/v0.7.0) on the path, Python 3, curl, OpenSSL and a local Docker socket. Use a trusted binary. Check the Docker context before running. If both `DOCKER_CONTEXT` and `DOCKER_HOST` are set, choose one. The command can pull the two pinned images. It does not need the application, a cluster, IMBH or AWS.

The command starts a temporary ClickHouse server and the Collector with the Compose configuration. A private Docker network connects them. Only random ports on IPv4 loopback publish HTTP. The run generates fresh credentials. The Collector writes to ClickHouse. The comparison uses the read-only profile. No host logs or existing data volumes are mounted.

## Read the trace comparisons

The sender posts 2,799 synthetic OTLP server spans for the fictional route `GET /example` in seven runs. Each comparison selects its own run ID and expects 200 requests per revision. The candidate can add at most one percentage point of 5xx responses. The absolute 5xx ceiling is 1% on each revision. The check verifies the counts, policy, JSON verdict and process exit code.

| Case | Baseline 5xx / requests | Candidate 5xx / requests | Expected compare result |
| --- | --- | --- | --- |
| 0 | 0 / 200 | 0 / 200 | pass, exit 0 |
| 1 | 0 / 200 | 3 / 200 | regression, exit 1 |
| 2 | 0 / 200 | 0 / 199 | inconclusive, exit 3 |
| 3 | 4 / 200 | 4 / 200 | regression, exit 1 |
| 4 | 4 / 200 | 0 / 200 | inconclusive, exit 3 |
| 5 | 0 / 200 | 2 / 200 | pass, exit 0 |
| 6 | 2 / 200 | 3 / 200 | regression, exit 1 |
| 0 with strict confidence | 0 / 200 | 0 / 200 | inconclusive, exit 3 |

Cases 3 and 6 exceed the candidate ceiling even though the relative change is within one percentage point. Case 4 detects an unhealthy baseline. Block promotion on regression or an inconclusive result. Verify that the baseline is healthy before restoring traffic to it.

## Read the counter snapshot comparisons

The check writes synthetic one-minute counter snapshots over a 15-minute UTC window to the temporary ClickHouse server. Each revision has an explicit inventory of two pod UIDs. Deadline comparisons require at least 99% of HTTP requests within two seconds, with 1,000 expected requests per revision and a 1% 5xx ceiling. Separate strict comparisons use a 0.1% 5xx ceiling and a two-percentage-point relative limit.

| Scenario | Expected compare result |
| --- | --- |
| 990 of 1,000 candidate requests within the deadline | pass, exit 0 |
| 989 of 1,000 candidate requests within the deadline | regression, exit 1 |
| Missing deadline bucket for one candidate pod | inconclusive, exit 3 |
| Missing 5xx series for one candidate pod | inconclusive, exit 3 |
| Request counter reset in one candidate pod | inconclusive, exit 3 |
| Strict confidence with zero 5xx out of 1,000 requests per revision | inconclusive, exit 3 |
| Strict confidence with zero 5xx out of 10,000 requests per revision | pass, exit 0 |

A successful check confirms the expected verdicts for these synthetic inputs. Use the service objectives and rollout runbook for actual promotion decisions. This command writes its fixtures to a temporary server, and the cluster still needs a source for aligned per-pod counter snapshots. [Dev rollout runbook](rollout-dev.md) · [Service objectives](https://github.com/chrysaor/jaypay-rs/issues/788)

## If the check fails

Check the binary version, available Docker memory and port binding first. Allow the Collector to flush its queue. Missing or partial evidence must hold a rollout. Do not reduce the sample floor to recover a pass. If cleanup fails, inspect only the resources with the printed `jaypay.rehearsal` label on the original daemon. After a process or daemon crash, check the labels on containers and networks named `jaypay-revgate-*` and confirm the exact run before removing anything. Other sessions can run at the same time.

## Before a Dev rollout

Check that the actual application emits the expected revision, namespace, deployment, route, status and a trusted test run ID. Match both revisions to their image digests. Verify the expected requests independently of traces. Never count retries as separate payments. Stop on a confirmed duplicate debit or unexplained discrepancy. Hold until the ledger and bank agree and the saga backlog has been checked. A traffic reversal cannot reverse a debit or a schema change. [Issue 32](https://github.com/chrysaor/jaypay-rs/issues/32) tracks cluster validation and [issue 788](https://github.com/chrysaor/jaypay-rs/issues/788) tracks the separate service objectives.
