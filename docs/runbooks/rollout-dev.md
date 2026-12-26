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

## Prepare evidence

For each stage observe both revisions concurrently for at least 180 seconds. Use Unix seconds for start and end. This rehearsal accepts a report for 60 seconds after the end. Use different Pod template hashes and image digests. Check them against the workload and the running image before preparing the report. A local tag by itself cannot identify an image.

- Count each HTTP attempt once. Count a 5xx or timeout once in errors. Require at least 200 requests and at most 1% errors on each side.
- Count each eligible logical payment initiated in the window once across retries. Each needs at least one HTTP attempt in the same window. Assign it to one revision throughout. Include a missing decision in payments. Count correct approvals and business refusals in decisions, and only those within three seconds in timely. Require at least 100 payments, 99% decisions and 95% timely, both ratios over all payments.
- Set reconciled to true only after comparing the ledger and bank outcomes for both sides. Include confirmed duplicate debits, unbalanced entries and unexplained differences in financial_errors. Any such finding stops the rehearsal. Keep identifiers and customer details out of the file.

## Act on the result

For HOLD, keep the current traffic share. Investigate missing or stale evidence, unresolved bank outcomes and mixed revisions. Gather a fresh window. For STOP, halt the experiment, preserve evidence and reconcile before retrying. Check compatibility of the schema and drain writers, consumers and the outbox before routing back. A rollback cannot reverse a debit.

PASS only describes the submitted Dev counts. The command does not collect or authenticate them, check traffic mix or judge saga delay. It grants no permission to publish, change traffic or promote an image. For a blue-green preview keep the test writes isolated. For a canary collect a new window after each step. Do not use trace counts as the denominator or the existing Service scrape as a per-revision counter. See [the roadmap](https://github.com/chrysaor/jaypay-rs/issues/788) for the separate production criteria and remaining work.
