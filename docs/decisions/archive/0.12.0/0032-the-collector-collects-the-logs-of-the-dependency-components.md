# 0032. The Collector collects the logs of the dependency components

## Release

0.12.0

## Status

accepted

## Context

Decision [0004](../0.10.0/0004-collector-reads-the-stdout-of-rust-services.md) made the Collector read the stdout of the services and of no other container. The logs of PostgreSQL, Kafka, Keycloak, Vault, the gateway, ClickHouse, Prometheus, Grafana and Argo CD stayed on the node and were gone with the pod. In [#137](https://github.com/chrysaor/jaypay-rs/issues/137) the reason of a restart of Grafana had to be read from the terminated container before the cluster was deleted.

On 2026-12-03 the owner compared the log collection with the common setup, where an agent on the node collects the logs of everything that runs on it, and asked for the missing part in [#141](https://github.com/chrysaor/jaypay-rs/issues/141).

## Options

- Keep collecting only the services.
- Collect a list of named components.
- Collect every container on the node but the Collector.

## Decision

The owner asked on 2026-12-03 for the Collector to collect the logs of the dependency components too. #141 left open which components, how they are told apart and how long they are kept.

- The Collector collects every container but the services, which it already reads, and itself. In the cluster it skips what `skippedLogs` of `deploy/envs/platform/dependency/otel-collector.yaml` names: Argo CD, the Envoy Gateway controller, `kube-system` and the storage provisioner. The first run that collected them stored 48623 component lines, 11 MB, 34618 of them from Argo CD and Envoy Gateway, the Collector peaked at 240 MiB of its 256 MiB and its memory limiter refused data. The proxies of the gateway stay. On Compose it is every container of the project, marked with the label `jaypay.logs=component`.
- A second receiver, `file_log/components`, does it and parses nothing. A line is stored as text with the time of the container runtime.
- The resource attribute `jaypay.logs=component` tells such a line from a service line. The logs dashboard starts with the services and shows the dependencies on request.
- The lines go to the same table and are kept for the same 72 hours.
- The Collector leaves its own log out, so that a line about a failed export does not feed itself.

## What we gave up

- A level, a logger and a trace id for these lines. Each component has a format of its own, and none is parsed.
- A list that says which components are collected. A new pod on the node is collected without a change, a noisy one too.
- ClickHouse and the Collector take the larger volume. The measurement is in the pull request.
- Whatever a component prints is stored and shown in Grafana. Vault in dev mode prints its unseal key and its root token at the start, and the receiver drops those two lines, [#150](https://github.com/chrysaor/jaypay-rs/issues/150). A secret that a component prints in another form is stored, and nothing looks for it.

## When to decide again

When one component writes so much that the others are hard to find or the Collector nears its memory limit, or when a cloud environment gets its own log store, #39.

## Links

- Issue [#141](https://github.com/chrysaor/jaypay-rs/issues/141)
- Decision [0004](../0.10.0/0004-collector-reads-the-stdout-of-rust-services.md)
