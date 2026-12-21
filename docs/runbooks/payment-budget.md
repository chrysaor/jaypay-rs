# Report the payment error budgets

Run `make payment-budget < counts.json` from the repository root. This offline report uses the last 28 complete UTC days, ending at 00:00 UTC today. The end is exclusive. Use one environment and one source in each report. The report never approves a release, sends a notification or writes to a cluster.

## Prepare the counts

Use the exact fields below. Supply one UTF-8 JSON object of at most 64 KiB. Set `source` to `synthetic` for a rehearsal or `observed` for verified event totals. Keep the evidence of origin and exclusions with the operator. The command checks consistency and cannot authenticate the source. Never include transaction IDs, customer details or bank replies.

- Use the UTC date of the first eligible attempt. Count one logical payment across retries, including retries on another day. Include timeouts, failed requests and payments still missing a decision at the agreed deadline in `eligible`. An operation that recovers after the deadline still used the budget.
- Count a technically correct decision by the deadline in `decided`. A correct business refusal counts here. Count the subset completed within two seconds of the first attempt in `within_2s`. The two objectives share the full eligible denominator.
- Count confirmed duplicate debits, unbalanced entries and unexplained discrepancies in `financial_errors`. Set `complete` only after the deadline has elapsed and all sources are accounted for. Set `reconciled` only after checking bank and ledger outcomes. A day with no traffic still needs an explicit, verified row.
- Use nonnegative integer counts below 2^63. Do not infer logical payments from HTTP response counters, sampled traces or terminal steps alone. The current three-day Prometheus history cannot supply this report.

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
