# 0256. One workload environment per cluster

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The platform example configured one Prometheus to scrape 27 application addresses across three namespaces. The external values also selected three namespaces, even though only Dev had workloads. A dashboard variable could hide a time series without preventing a query for it. A shared store also gave every environment the same three-day history.

## Options

A separate monitoring stack per namespace would still need to separate gateway discovery, node logs and access to storage. A cluster per workload environment keeps the existing platform Services and makes their local addresses unambiguous. This costs more if several environments need to run at once.

## Decision

The cluster owns one selection. Kind derives it from the source of the workloads. External bootstrap requires an explicit selection. Bind the platform namespace on creation and refuse conflicting owners, foreign workload namespaces and unlabelled or mismatched platform claims. Never attach old shared history as the history of one environment.

Pass the selection through the platform ApplicationSet. Scope service discovery, gateway metrics, log file selection and OTLP ingress to that cluster. Only Dev discovers individual payment Pods for the rehearsal. Prometheus retains Local, Dev and Prod samples for 3, 7 and 35 days respectively. The retention setting applies to the whole store. Each cluster needs its own credentials and alert destinations.

## Validation

In isolated runs of the pinned Prometheus image each configuration registered nine application targets in its own namespace. Promtool validated 123 rules in Local and Prod and 134 in Dev. The Collector tests feed records from different namespaces through the rendered configuration. Bootstrap tests exercise old volumes and conflicting environments without applying a live change.

## What we gave up

Existing installations require a planned transition. A label checks the declared owner, but cannot prove the contents of a restored disk. A cluster administrator can change the binding. The Collector still needs trusted read access to node log files. A separate cluster cannot prevent an operator from reusing the wrong external notification credentials.

## When to decide again

Review storage and sample continuity before trusting a 28-day measurement. A configured duration does not prove the disk can hold it. Reconsider the boundary before introducing staging or a shared cluster.

## Links

- [Payment evidence and release controls](https://github.com/chrysaor/jaypay-rs/issues/788)
- [Transition and restore procedure](../runbooks/observability-isolation.md)
- [Prometheus storage](https://prometheus.io/docs/prometheus/latest/storage/) and [security model](https://prometheus.io/docs/operating/security/), reviewed 2026-12-26
