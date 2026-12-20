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

## Prepare evidence

For each stage observe both revisions concurrently for at least 180 seconds. Use Unix seconds for start and end. This rehearsal accepts a report for 60 seconds after the end. Use different Pod template hashes and image digests. Check them against the workload and the running image before preparing the report. A local tag by itself cannot identify an image.

- Count each HTTP attempt once. Count a 5xx or timeout once in errors. Require at least 200 requests and at most 1% errors on each side.
- Count each eligible logical payment initiated in the window once across retries. Each needs at least one HTTP attempt in the same window. Assign it to one revision throughout. Include a missing decision in payments. Count correct approvals and business refusals in decisions, and only those within three seconds in timely. Require at least 100 payments, 99% decisions and 95% timely, both ratios over all payments.
- Set reconciled to true only after comparing the ledger and bank outcomes for both sides. Include confirmed duplicate debits, unbalanced entries and unexplained differences in financial_errors. Any such finding stops the rehearsal. Keep identifiers and customer details out of the file.

## Act on the result

For HOLD, keep the current traffic share. Investigate missing or stale evidence, unresolved bank outcomes and mixed revisions. Gather a fresh window. For STOP, halt the experiment, preserve evidence and reconcile before retrying. Check compatibility of the schema and drain writers, consumers and the outbox before routing back. A rollback cannot reverse a debit.

PASS only describes the submitted Dev counts. The command does not collect or authenticate them, check traffic mix or judge saga delay. It grants no permission to publish, change traffic or promote an image. For a blue-green preview keep the test writes isolated. For a canary collect a new window after each step. Do not use trace counts as the denominator or the existing Service scrape as a per-revision counter. See [the roadmap](https://github.com/chrysaor/jaypay-rs/issues/788) for the separate production criteria and remaining work.
