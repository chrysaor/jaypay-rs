# Rehearse a Dev rollout

Run `make rollout-dev` from the repository root. The command reads one JSON object on standard input, writes a verdict and changes no environment. Use synthetic payments and isolated test funds. Never pass live bank credentials or send a second charge to a preview.

## Try the boundary

```sh
end=$(date +%s)
make rollout-dev <<EOF
{
  "environment": "dev", "policy": "dev-v1",
  "start": $((end - 180)), "end": $end, "reconciled": true,
  "baseline": {
    "revision": "6d5f7c8b9d",
    "digest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "requests": 200, "errors": 2, "payments": 100,
    "decisions": 99, "timely": 95, "financial_errors": 0
  },
  "candidate": {
    "revision": "7d5f7c8b9d",
    "digest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "requests": 200, "errors": 2, "payments": 100,
    "decisions": 99, "timely": 95, "financial_errors": 0
  }
}
EOF
```

The example gives PASS. Change the candidate to 199 requests for HOLD, three errors for STOP or one financial error for STOP even with one payment. Only PASS returns success. Read the printed verdict to distinguish the other two because make returns the same failure code for both.

## Check evidence for one stage

Use `make rollout-dev-stage` to check an evidence window against a separately prepared Dev stage plan. Record the plan from the intended rollout and running artifacts. Keep its run ID, stage ID, activation time in Unix seconds and ordered baseline and candidate revision and digest pairs separate from the observed report. Use a new stage ID for each traffic change and for a new stage after rollback.

The command reads one JSON object with `expected` and `observed`. The observed envelope carries its own run and stage IDs and the same report used by `make rollout-dev`. The IDs and artifact pairs must match, and the report window must begin at or after stage activation. A mismatch or stale window yields HOLD. A reported financial error takes precedence and yields STOP. A retry of the same stage and evidence gives the same result while the window is fresh.

```sh
python3 - <<'PY' | make rollout-dev-stage
import json
import time

end = int(time.time())
start = end - 180
baseline = {"revision": "6d5f7c8b9d", "digest": "sha256:" + "a" * 64}
candidate = {"revision": "7d5f7c8b9d", "digest": "sha256:" + "b" * 64}
counts = dict(requests=200, errors=2, payments=100,
              decisions=99, timely=95, financial_errors=0)
stage = dict(run_id="synthetic-1", stage="canary-1")
policy = dict(environment="dev", policy="dev-v1")
expected = dict(**stage, **policy, stage_started_at=start,
                baseline=baseline, candidate=candidate)
report = dict(**policy, start=start, end=end, reconciled=True,
              baseline=dict(**baseline, **counts),
              candidate=dict(**candidate, **counts))
print(json.dumps(dict(expected=expected, observed=dict(**stage, report=report))))
PY
```

The synthetic example yields PASS. Set `stage_started_at=start + 1` to simulate evidence that overlaps a previous stage and yields HOLD. The check depends on a trusted stage plan and reports a verdict without storing decisions or changing traffic.

## Check Pod coverage for one stage

Run `make rollout-dev-stage-pods` when a rehearsal requires Pod evidence. This command keeps the Dev thresholds and requires a `pods` object inside both `expected` and `observed`. The original stage command accepts only the original shape. Choose the command before reading the report. Never retry with weaker evidence to obtain PASS.

For a synthetic example, use the stage example above with the new command and replace its final print statement with these lines.

```python
expected["pods"] = {
    "pod-a": dict(**baseline, cohort="baseline", start=start, end=end),
    "pod-b": dict(**candidate, cohort="candidate", start=start, end=end),
}
observed = dict(**stage, report=report, pods={
    "pod-a": dict(**baseline, cohort="baseline", start=start, end=end),
    "pod-b": dict(**candidate, cohort="candidate", start=start, end=end),
})
print(json.dumps(dict(expected=expected, observed=observed)))
```

For a real comparison, derive expected membership independently from the Dev payment workload history. Build observed membership from coverage records. Use Pod UIDs as keys. For each UID give the traffic group, Pod template hash, digest of the running platform manifest and one continuous interval in whole Unix seconds within the report window. Include the start and exclude the end. Both groups must cover the entire window. Replacement Pods may overlap. Every UID and interval must agree even if another Pod covered the gap. Shorten only the observed interval of pod-b by one second to rehearse HOLD.

Hold if a Pod leaves and rejoins during the window, if serving during drain is uncertain or if you cannot link the platform manifest to the release. DNS addresses may be reused. The current Dev scrape alone cannot establish this history. Matching records do not prove their origin or which payments a Pod handled.

## Replay a simulated observation

Use `make rollout-dev-observe` to check a stable Dev window against simulated API responses. The command reads one UTF-8 JSON object up to 4 MiB from standard input. It prints only a rehearsal verdict. It has no network client, credentials or storage. Keep real Pod objects, customer data and credentials out of the input.

Run this example from the repository root. It uses two synthetic payment Pods and a three-minute window ending one second ago.

```sh
PYTHONPATH=scripts/cluster python3 - <<'PY' | make rollout-dev-observe
import json
import time
from test_dev_observer import capture

data = capture()
shift = int(time.time()) - 1001
data["expected"]["stage_started_at"] += shift
for window in (data["observed"]["report"], data["pods"], data["slices"]):
    window["start"] += shift
    window["end"] += shift
for source in ("up", "requests"):
    for series in data[source]["data"]["result"]:
        for pair in series["values"]:
            pair[0] += shift
print(json.dumps(data))
PY
```

Expect PASS. Before printing the JSON, remove one sample with `data["up"]["data"]["result"][0]["values"].pop()` to get HOLD. Keep that gap and set `data["observed"]["report"]["candidate"]["financial_errors"] = 1` to get STOP. Malformed JSON, duplicate keys and oversized input hold before the report can be read.

The [fixture](../../scripts/cluster/test_dev_observer.py) shows the fields. Keep the original stage plan and counts in `expected` and `observed`, without a Pod map. Set `context` to `dev`. Supply the following independent records.

- `artifacts` holds the payment image entries for baseline and candidate. The Pod specification must pin the image index. The running image ID must name the same repository and the planned platform manifest. The rehearsal checks the supplied mapping only.
- `pods` and `slices` each contain a complete list with a resource version, the start and end of watch coverage in Unix seconds and an empty event list. Use the payment traffic Service for the EndpointSlices. Each slice must list exactly the two TCP ports in the [Service template](../../deploy/charts/service/templates/service.yaml), `http` on 8080 and `management` on 9080. A healthy scrape alone cannot establish that the slice lists the payment port. Require one ready, serving IPv4 endpoint per ready payment Pod. The replay supports one container per Pod and no restarts. Start over after any change, drain, interrupted watch or expired resource version. Never remove events to make a window pass.
- `up` and `requests` hold raw matrix responses for the Dev payment job `jaypay-rollout` and its `rollout_http_server_requests_seconds_count` series. Use original timestamps in the half-open report window. Every expected address must respond on port 9080. Require successful scrapes within the ten-second cadence and matching timestamps on every series. Counter resets and incomplete or changing series hold the window. At least one replica of each revision must show an increase within one `POST /payment/request` or `POST /payment/checkout/{sessionId}/approve` counter series. Either route and any HTTP status can show an attempt. Match the checkout route template. Keep full scrape coverage for every replica, including idle ones.

A pass means the simulated samples and stable membership agree and both revisions recorded payment responses. The [HTTP counter](../../backend/libs/common/src/server.rs) advances when the service answers. An increase cannot establish when an attempt began or how many distinct payments it represents. Use the separate payment counts and reconciliation evidence to judge volume and outcomes. The replay cannot prove uninterrupted service between samples, detect a fabricated watch history or assign individual payments to replicas. Follow the rollback checks below before routing back. See [decision 0261](../decisions/archive/0.23.0/0261-replay-a-stable-dev-payment-window.md).

## Prepare evidence

For each stage observe both revisions concurrently for at least 180 seconds. Use Unix seconds for start and end. This rehearsal accepts a report for 60 seconds after the end. Use different Pod template hashes and image digests. Check them against the workload and the running image before preparing the report. A local tag by itself cannot identify an image.

- Count each HTTP attempt once. Count a 5xx or timeout once in errors. Require at least 200 requests and at most 1% errors on each side.
- Count each eligible logical payment initiated in the window once across retries. Each needs at least one HTTP attempt in the same window. Assign it to one revision throughout. Include a missing decision in payments. Count correct approvals and business refusals in decisions, and only those within three seconds in timely. Require at least 100 payments, 99% decisions and 95% timely, both ratios over all payments.
- Set reconciled to true only after comparing the ledger and bank outcomes for both sides. Include confirmed duplicate debits, unbalanced entries and unexplained differences in financial_errors. Any such finding stops the rehearsal. Keep identifiers and customer details out of the file.

## Act on the result

For HOLD, keep the current traffic share. Investigate missing or stale evidence, unresolved bank outcomes and mixed revisions. Gather a fresh window. For STOP, halt the experiment, preserve evidence and reconcile before retrying. Check compatibility of the schema and drain writers, consumers and the outbox before routing back. A rollback cannot reverse a debit.

PASS only describes the submitted Dev counts. The command does not collect or authenticate them, check traffic mix or judge saga delay. It grants no permission to publish, change traffic or promote an image. For a blue-green preview keep the test writes isolated. For a canary collect a new window after each step. Do not use trace counts as the denominator or the existing Service scrape as a per-revision counter. See [the roadmap](https://github.com/chrysaor/jaypay-rs/issues/788) for the separate production criteria and remaining work.

## Check a planned return in Dev

Run `make rollout-dev-rollback` with one synthetic JSON object on standard input, up to 4 MiB. The [fixture](../../scripts/cluster/test_dev_rollback.py) shows the three records. Keep real transactions, credentials and Pod data out of the input.

1. Keep the original Dev plan as `forward`. Use a new stage in the same run for the return. Supply the full simulated observation as `replay`. Its baseline is the version being withdrawn and its candidate is the original baseline. Match both revisions and digests. The stable window starts at or after the new stage starts. The same payment activity, scrape, reconciliation and freshness checks apply.
2. After the window ends, fence new writes. Keep the fence in place while checking every replica, including work already claimed. Record the run and return stage in `drain.run_id` and `drain.stage`, the two revision and digest pairs in `source` and `target`, and the report bounds in `window_start` and `window_end`. Require `window_end <= fenced_at <= checked_at <= now` in Unix seconds. The original 60-second evidence lifetime still runs from the window end.
3. Require `write_fenced`, `schema_compatible` and `reconciled` to be true. Check that the returning binary can read and write the migrated schema. Require zero active `writers`, `in_flight` payments, `unknown_bank` outcomes, outstanding Kafka `consumers` work, pending or claimed `outbox` deliveries and `financial_errors`. A confirmed financial error in the report or drain takes priority and returns STOP. Resolve uncertain bank outcomes by inquiry before retrying.

Missing or conflicting evidence holds the rehearsal. A repeated input cannot extend the window. PASS only means the supplied evidence agrees. The command cannot authenticate a fence, prevent duplicate effects, reverse a debit or migration, or route traffic. During an incident preserve the stop and reconcile. Never generate new payment traffic to make a rehearsal pass.
