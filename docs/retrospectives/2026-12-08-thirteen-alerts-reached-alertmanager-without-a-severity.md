# Thirteen alerts reached Alertmanager without a severity

## What happened

On 2026-12-08, 13 of the 48 alerts of `infra/docker/prometheus/alerts.yml` on `develop` had no `severity` and no `service`, and `docs/alerts.md` did not list them. Decision 0081 says every alert carries both. Alertmanager sends an alert without `severity` to its default route, the one of a warning: after 30 seconds, every 12 hours and without `@here`. Three of the 13, `BankClaimsDoNotReconcile`, `BankStatementDifferencesUnresolved` and `BankBalanceDifferencesUnresolved`, say that money may have moved wrongly, which is critical. Without `service`, the 13 were also grouped apart from the other alerts of their service, and `ServiceDown` did not hold them back.

It was found while another branch was merged with `develop`, because its three new alerts had no severity either and the alerts above them did.

## Cause

The branch that added the severities, for [#27](https://github.com/chrysaor/jaypay-rs/issues/27), labelled the alerts that existed when it was written. The refund, approval, bank statement and bank balance alerts came from other branches. The merge kept both sides, which was a merge without a conflict in the lines of these alerts, and nobody labelled the ones that came from the other side.

## Fix

Each of the 13 has its severity and its service, the rule tests expect both labels, and `docs/alerts.md` lists the 13.

## Why the checks missed it

`promtool test rules` compares the alerts with what the tests expect, and the tests of the 13 expected no labels. Nothing compared the rules with the decision or with `docs/alerts.md`.

## What changed so it is caught next time

`scripts/alert_rules.py` runs in the `charts` step of `make verify`. It fails for an alert whose severity is not `critical` or `warning`, for an alert that names no service in its labels and groups its expression without `service`, for an alert that `docs/alerts.md` does not list or lists with another severity, and for a row of an alert that is gone.

## What an operator does with a cluster that ran the code

Nothing after the upgrade. Before it, the 13 alerts were delivered, as warnings. An operator who saw one of the three critical ones in the last days treats it as critical.
