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
- **What cannot be compared is not accepted**: a top-up that was not compared, evidence that reached its longest length, and an entry without a top-up that no walk that reached the end of the journal has shown yet.
- **An entry without a top-up shows the entries of the last walk that reached the end of the journal.** A walk adds the entries of one id page by page, so before its end the row holds a part, and that part can be exactly what was accepted while an entry that joined later is not read yet, or exactly what was accepted before an entry joined that made the alert fire. Comparing the part would hide the first or silence the second, and counting every accepted finding as open during a walk made the alert fire in every pass, because the journal is always longer than a page, so an acceptance of this kind was worth nothing. Wallet migration `0012` adds the column `ledger_walked_whole` to `top_up_ledger_finding`. The first page of a walk that sees a finding again copies `ledger` there when the pass before walked the whole journal, and the gauge, the list and the action read `ledger` when the last pass of the finding has `walk_verified` and `ledger_walked_whole` otherwise. Each step so writes only the rows of its page, and the end of a walk moves no row: copying every finding in the statement that ends the walk has no bound on its rows under the statement limit of 10 seconds. No trigger keeps the column.

## What we gave up

The evidence is the fingerprint: a change of its form ends every acceptance at once. A value that changes and changes back is accepted again. A finding with cut evidence keeps its alert. Findings are accepted one at a time. An entry that joins or leaves an accepted entry without a top-up counts only at the end of a walk that reached the end of the journal, and not while every walk is given up. Rows that a build of develop from before this change left under a pass that walked the whole journal hold only the entries of the last page that showed them, and count as whole until the next walk reaches the end. All of it is in [limitations](../limitations.md#wallet-service).

## When to decide again

When the walk of the journal is given up so often that an entry that joined waits too long, when many findings have to be accepted at once, or when an acceptance has to settle money.

## Links

- [#688](https://github.com/chrysaor/jaypay-rs/issues/688)
- [0209](0209-a-pass-over-the-top-ups-goes-on-across-instances-and-a-finding-is-cleared-only-when-seen-mended.md)
