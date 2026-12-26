# Report the payment error budgets

Run `make payment-budget < counts.json` from the repository root. This offline report uses the last 28 complete UTC days, ending at 00:00 UTC today. The end is exclusive. Use one environment and one source in each report. The report never approves a release, sends a notification or writes to a cluster.

## Prepare the counts

Use the exact fields below. Supply one UTF-8 JSON object of at most 64 KiB. Set `source` to `synthetic` for a rehearsal or `observed` for verified event totals. Keep the evidence of origin and exclusions with the operator. The command checks consistency and cannot authenticate the source. Never include transaction IDs, customer details or bank replies.

- Use the UTC date of the first eligible attempt. Count one logical payment across retries, including retries on another day. Include timeouts, failed requests and payments still missing a decision at the agreed deadline in `eligible`. An operation that recovers after the deadline still used the budget.
- Count a technically correct decision by the deadline in `decided`. A correct business refusal counts here. Count the subset completed within two seconds of the first attempt in `within_2s`. The two objectives share the full eligible denominator.
- Count confirmed duplicate debits, unbalanced entries and unexplained discrepancies in `financial_errors`. Set `complete` only after the deadline has elapsed and all sources are accounted for. Set `reconciled` only after checking bank and ledger outcomes. A day with no traffic still needs an explicit, verified row.
- Use nonnegative integer counts below 2^63. Do not infer logical payments from HTTP response counters, sampled traces or terminal steps alone. Local and Dev retain fewer than 28 days. Even with the [35-day Prod setting](observability-isolation.md), confirm continuity, per-replica coverage and reconciliation against the payment records before counting a day.

## Check observed coverage

Select the expected environment independently of the input. For example, run `PAYMENT_BUDGET_ENVIRONMENT=prod make payment-budget < counts.json` for Prod. The supported values are `local`, `dev` and `prod`. A successful Dev report describes Dev only.

Use `payment-28d-v2` with `source` set to `observed`. Include the following fields on **each** of the 28 days, alongside the counts and flags above.

```json
{
  "environment": "prod",
  "source": "observed",
  "expected": {"pod-a": [0, 86400], "pod-b": [0, 40000], "pod-c": [39000, 86400]},
  "covered": {"pod-a": [0, 86400], "pod-b": [0, 40000], "pod-c": [39000, 86400]}
}
```

Use the Pod UID as the key. The example shortens the IDs. Record seconds from the start of the UTC day, including the first second and excluding the end. Clip a lifetime at midnight. The example has an overlap during replacement.

- Build `expected` from an independent inventory of payment replicas that could receive requests. Build `covered` from independently verified, continuous observation of each replica. Never infer continuity from the first and last samples alone.
- Require an exact match for each replica, even when another replica covers the whole day. If the union has a gap, a UID is missing or a day belongs to another environment, hold the report. Use a verified empty payment count for quiet days.
- This format allows one continuous interval per UID per day. If a restart splits coverage, the evidence is too large or an interval cannot be verified, set `complete` to false and investigate. Never fill a gap or discard a replica to make the report fit.

An observed v1 report lacks this evidence and returns `HOLD`. Rebuild it from its sources. Keep the expected environment unset for synthetic v1 rehearsals. The command checks the supplied records offline. It cannot authenticate their origin, identify a release or authorize traffic.

## Try a synthetic window

```sh
python3 - <<'PY' | make payment-budget
import datetime
import json

today = datetime.datetime.now(datetime.timezone.utc).date()
days = [
    dict(date=(today - datetime.timedelta(days=n)).isoformat(), eligible=10000,
         decided=9995, within_2s=9950, financial_errors=0, complete=True, reconciled=True)
    for n in range(1, 29)
]
print(json.dumps(dict(policy="payment-28d-v1", source="synthetic", days=days)))
PY
```

For 280,000 eligible payments, 140 errors consume half the decision budget of 280. The latency budget is 2,800, with 1,400 remaining. Sum the events before division so quiet days do not carry the weight of peak days.

## Interpret the report

The [initial objectives](https://github.com/chrysaor/jaypay-rs/issues/788) allow one bad decision per 1,000 eligible payments and one late or missing decision per 100. Round the allowance down to whole events. Subtract bad events to get the signed remainder. Exactly zero means the objective is met but there is no room for another failure at that volume. Fewer than 1,000 events therefore give no whole decision error to spend.

| Status | Operator action |
| --- | --- |
| `AVAILABLE` | Both budgets have room. Review exposure, coverage and the separate rollout evidence before considering a change. |
| `EXHAUSTED` | At least one budget has no room. Investigate the affected objective and hold routine releases under the proposed policy. |
| `HOLD` | Resolve invalid or incomplete input, duplicate dates, missing reconciliation or a window without traffic. Rebuild the report. |
| `STOP` | A confirmed financial error takes priority over missing days and remaining budget. For verified observed data, stop exposure and reconcile. A synthetic stop only rehearses the response. |

Only `AVAILABLE` exits successfully. Even this result is a shadow calculation. Read `mode` and `source` before interpreting the counts. If the source is missing, verify the origin of the report immediately before acting on it. The [Dev rehearsal](rollout-dev.md) and [HTTP burn signals](../observability.md#dev-payment-http-error-budget) answer separate questions.

## Rehearse a fixed sample before a canary

Plan each stage separately from the 28-day budget. These examples use the proposed production thresholds in [#788](https://github.com/chrysaor/jaypay-rs/issues/788). They grant no approval. A confirmed financial error always stops the rehearsal, even on the first payment.

Choose one row **before** observing outcomes. Count distinct eligible payments per revision, with one technical decision per payment and the same deadline as above. A failure here is a missing or incorrect technical decision by that deadline. For example, one failure among 3,000 payments meets the observed 99.9% objective but leaves too much uncertainty for the zero-failure plan. Do not switch rows or keep sampling until the result looks favorable.

| Allowed failures | Exact minimum | Planned payments | 1% | 5% | 25% | 50% |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | 2995 | 3000 | 30000 | 6000 | 1200 | 900 |
| 1 | 4742 | 4742 | 47420 | 9484 | 1897 | 949 |
| 2 | 6294 | 6294 | 62940 | 12588 | 2518 | 1259 |
| 3 | 7752 | 7752 | 77520 | 15504 | 3101 | 1551 |

The last four columns give **seconds** at a steady 10 eligible payments per second across both revisions. Divide the planned count by the candidate rate, round up and allow at least 900 seconds. The baseline receives the remaining share. At 1%, the zero-failure plan takes 8 hours 20 minutes just for the payment floor. At 100% there is no concurrent baseline. Continue monitoring separately. Never increase exposure to collect samples.

The exact minimum is the smallest sample size for which the [one-sided exact binomial upper limit](https://itl.nist.gov/div898/software/dataplot/refman2/auxillar/exacbino.htm) at 95% confidence is at most 0.1%. Equivalently, at a true failure probability of 0.001 the probability of observing at most the allowed failures is at most 0.05. The planned count also enforces the 3,000-payment floor. Run `make verify STEPS=scripts` to check each boundary and the time estimates.

These estimates assume independent outcomes at a constant failure rate and one fixed assessment per sample. They give no joint guarantee across stages or revisions. Agree on a separate plan for clustered merchants, repeated comparisons and differences from baseline. Allow time for both revisions to reach 10,000 HTTP requests each, for decisions to mature and for reconciliation. Hold if the evidence is incomplete or the approved observation window is too short.
