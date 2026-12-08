# 0096. The Collector waits for ClickHouse before it starts

## Release

0.15.0

## Status

accepted

## Context

On a cluster the `otel-collector` pod restarted once or twice at every cold start. `make k8s-up` reported it on 2026-12-06 and on 2026-12-08, also on a machine without load, with the same last exit each time:

```
Error: cannot start pipelines: failed to start "clickhouse" exporter: create database: dial tcp <service address>:9000: i/o timeout
```

The exporter runs with `create_schema: true`, so it connects to ClickHouse when the Collector starts, once, for the `dial_timeout` of 10 seconds, and the Collector exits when that fails. A record of one start on 2026-12-08, taken every 5 seconds, shows the order: the network policies of the namespace were there, the Collector ran while the ClickHouse pod was still pending, ClickHouse was ready 10 seconds later, the Collector had exited by then, and its second start ran. Compose does not show it, because there the Collector starts after ClickHouse is healthy, `depends_on` with `service_healthy`.

Decision 0038 of the Java version accepted the restarts of a cold start and let no workload wait for its dependency. `deploy/README.md` still said so. [#367](https://github.com/chrysaor/jaypay-rs/issues/367) asked that the Collector starts without a restart whatever the order, or that the restart is shown to lose nothing.

## Options

- An init container that waits until ClickHouse accepts a connection, the order of Compose.
- `create_schema: false`, so that the exporter connects only when it sends. ClickHouse then creates the tables itself, and their definition has to follow each version of the exporter.
- Leave it, measure what a restart loses and leave the Collector out of the report by name.

## Decision

The owner picked the init container on 2026-12-08.

- The dependency chart takes `waitFor`, a list of `host`, `port`, `image` and `resources`, and the DaemonSet of the Collector gets an init container for each entry that runs `nc -z` against it every second until it answers. `deploy/envs/platform/dependency/otel-collector.yaml` names `clickhouse` and `9000`, the address of the exporter.
- The init container runs the image of ClickHouse that the environment already runs, by the same digest, because it has a shell and `nc`, is scanned with the other images and adds no image to the stack. It runs as the user of the pod, with a read-only root file system, no capability, and a memory limit of 32Mi.
- `scripts/collector_start.py`, run by `check-deploy`, reads the exporters of the rendered configuration and fails when one that creates its schema at the start has no init container that names its host and port.
- The other workloads keep the rule of decision 0038: a service waits up to 120 seconds for its database and for Vault by itself, decision [0039](archive/0001-0050/0039-a-service-waits-120-seconds-for-its-database-and-for-vault.md), and a restart at a cold start is not a fault.

## What we gave up

- The image of ClickHouse is pulled on every node that runs the Collector, only to run `nc`. On the local cluster that is the one node that has it already.
- The digest of that image is written in two files of `deploy/envs/platform/dependency`. Nothing fails when they differ.
- A Collector whose ClickHouse never answers stays in `Init` and collects nothing, where it restarted before. Both show in `kubectl get pods`, and neither raises an alert.
- The wait holds only at the start. When ClickHouse goes away later, the exporter retries for 300 seconds and then drops what it holds, as before.

## When to decide again

When the Collector gets a second exporter that connects at its start, or when the exporter can retry its first connection by itself.

## Links

- [#367](https://github.com/chrysaor/jaypay-rs/issues/367)
