# 0193. Dev rehearsal and production rollout use separate thresholds

## Release

0.21.0

## Status

open

## Context

The owner asked for lighter limits for Dev tests and a small initial traffic share and a minimum sample for production. Dev needs to exercise the decision with a small synthetic workload. The initial production policy needs enough observations to support a 0.1% failure bound.

## Options

- Apply one threshold profile across environments.
- Use a lighter profile in Dev and require separate production evidence.

## Decision

Use the approved initial profiles in #788. Dev can rehearse the decision offline with supplied counts. The initial production canary starts at 1% and requires at least 3,000 distinct eligible payments per revision, plus a predeclared statistical comparison. With zero failures and independent observations at one fixed evaluation, a one-sided 95% upper confidence bound on the failure probability is about 0.150% at 2,000 observations and 0.0998% at 3,000. Stop when there is a confirmed duplicate debit or ledger discrepancy in either environment.

## What we gave up

Dev results qualify only Dev rehearsal. A small traffic share can take longer to collect the required observations. Existing trace identity helps diagnose revisions, and the single target per Service and three-day metric retention still limit SLO evidence.

## When to decide again

Review the upper bounds and exposure limits after collecting per-revision production evidence. Validate the statistical plan and the live gate before enabling traffic changes. The approved starting thresholds do not establish a measured live SLO or approve a new component.

## Links

- [#788](https://github.com/chrysaor/jaypay-rs/issues/788)
- [#32](https://github.com/chrysaor/jaypay-rs/issues/32)
- [Dev rollout rehearsal](../../../runbooks/rollout-dev.md)
