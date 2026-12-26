# The smoke counted the processes that Prometheus reads

## What happened

The smoke of `main` failed on the merge of [#1066](https://github.com/chrysaor/jaypay-rs/pull/1066), which gave the checks against the ledger a process of their own: `Prometheus does not scrape every service on port 9080 after 60s (12 of 12 targets up on port 9080, expected 9)`. The stack was right. All twelve processes were up and scraped. What came after that line of the smoke did not run.

## Cause

`smoke.sh` compared the number of targets with the number of names in its list of services. #1066 added three processes to Compose, to the charts and to Prometheus, and not to the smoke.

## Fix

The smoke has a list of the processes of the jobs beside its list of the services, and compares the names of the targets with both, `scripts/stack/scrape_targets.py`. It says which process is missing, not expected or scraped twice.

## Why the checks missed it

CI runs the smoke on a push to `main` and not on a pull request. CONTRIBUTING says that `make k8s-up` and `make k8s-smoke` may be due before the merge of a change of a workload. For #1066 the cluster was started and measured, and `make k8s-smoke` was not run on it, and the PR did not say so.

## What changed so it is caught next time

A test in `make verify STEPS=scripts`, which every PR runs, compares the two lists of the smoke with the targets of `prometheus.yml`. It failed on the three missing names before the fix. A process that is added to Prometheus now fails its own PR until the smoke knows it.
