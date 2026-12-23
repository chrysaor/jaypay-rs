# 0212. A finding is accepted as it is shown, and counts again once it shows something else

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

The [passes over the top-ups and the ledger](0209-a-pass-over-the-top-ups-goes-on-across-instances-and-a-finding-is-cleared-only-when-seen-mended.md) keep a finding open until a pass sees it mended. A finding that nothing can mend, such as one of a top-up the ledger refused, kept the critical alert `WalletTopUpsDifferFromTheLedger` firing. A pass overwrites what a finding shows each time it sees it.

## Options

1. Who accepts: one operator, only an admin, or two persons under the approval of an action on money.
2. Whether an acceptance can be withdrawn.
3. What an acceptance is tied to: a hash or a revision of the finding, or a copy of what both sides showed.
4. What it changes: the result of the pass, so that accepted findings alone end as `PASS`, or only what the alert counts.

## Decision

On 2026-12-23 the owner confirmed one operator with a reason and a reference to the evidence, an acceptance that can be withdrawn, and the page in a change of its own after the routes.

- **One operator**, because the action moves no money, ends by itself when the values change, and keeps who did it and why. Resolving a difference of the bank statement has the same weight and the same role.
- **A row in `top_up_ledger_finding_action`** holds the finding, the staff member, the reason, the reference and a copy of what both sides showed. Rows are only added. A withdrawal is one more row, because without it a mistake would keep a critical alert off until the values change, and only a change of the data by hand would undo it.
- **An acceptance holds while the finding shows the copy.** The gauge, the list and the action read one SQL expression. Another value, another kind and a difference that comes back after it was mended all count. The copy is needed as evidence anyway, and comparing it stays right beside a build that knows no revision.
- **The caller sends back the values it saw**, and the action compares them with the row under its lock, so nobody accepts a value they did not see.
- **The pass reads no acceptance.** Its result says what it saw, so an accepted finding still ends it as `MISMATCH`.
- **What cannot be compared is not accepted**: a top-up that was not compared, evidence that reached its longest length, and an entry without a top-up whose last pass has not walked the whole journal. The last one also does not hold as accepted until the walk has ended. A walk adds the entries of one id page by page, so before its end the finding can show exactly what was accepted while an entry that joined later is not read yet.

## What we gave up

The evidence is the fingerprint: a change of its form ends every acceptance at once. A value that changes and changes back is accepted again. A finding with cut evidence keeps its alert. Findings are accepted one at a time. An accepted entry without a top-up counts as open while a walk of more than one page goes on, so its alert can fire in every pass. Silence would need the pass to keep the evidence of the last whole walk apart from that of the walk that goes on. All of it is in [limitations](../limitations.md#wallet-service).

## When to decide again

When accepted entries without a top-up make the alert fire in every pass, when many findings have to be accepted at once, or when an acceptance has to settle money.

## Links

- [#688](https://github.com/chrysaor/jaypay-rs/issues/688)
- [0209](0209-a-pass-over-the-top-ups-goes-on-across-instances-and-a-finding-is-cleared-only-when-seen-mended.md)
