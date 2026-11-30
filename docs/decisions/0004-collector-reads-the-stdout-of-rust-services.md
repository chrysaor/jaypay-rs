# 0004. The Collector reads the stdout of the Rust services from the container log files

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

A Rust service writes its logs to stdout as JSON lines and sends only its traces over OTLP, see [0003](0003-logs-on-stdout-traces-over-otlp.md). Nothing read stdout, so the logs of money-aggregation-service were not in ClickHouse and the step of `make smoke` that looks for the logs of every service failed for it. [#9](https://github.com/chrysaor/jaypay-rs/issues/9) asks the Collector to read the container logs: the `filelog` receiver on the log files of the node, one Collector per node in the cluster, the same receiver on the Docker log files in Compose, and the stdout of the Java images not collected a second time, because they keep sending their logs over OTLP until they are replaced. The owner fixed the shape for this change: the Collector alone, with its `filelog` receiver, as a DaemonSet that also takes OTLP; the Java logs and the Rust logs in the same table with the same `ServiceName`, `SeverityText`, `TraceId` and `SpanId`; no Docker socket in the Collector; the least privilege it needs, with every hardening it gives up named.

## Options

Only one design was recorded, the one above. Three choices were left inside it:

- How to pick the Rust lines. A path names the container in the cluster, `/var/log/pods/<namespace>_<pod>_<uid>/<container>/`, but in Compose the Docker log file is named after the container id alone.
- Which user reads the files. Docker keeps `/var/lib/docker/containers` and each container directory at mode `0710` for root, and the log files at `0640`. A non-root user cannot list the directory, with the group `0`, or with `cap_add: [DAC_READ_SEARCH]`, which Docker does not give to a non-root process. Measured on Docker 29.5 with colima. The pod log directories of the kubelet are `0755`, and through them a member of the group `0` can read the files, also where they point into `/var/lib/docker/containers` with the Docker runtime of minikube.
- One configuration for both stacks, or one for each.

## Decision

- One `config.yaml` serves Compose and the cluster. Its `file_log` receiver, the new name of `filelog` in the contrib image 0.165.0, feeds the logs pipeline next to `otlp`. The image stays the one the repository already uses, which has the receiver.
- In Compose the Collector reads `/var/lib/docker/containers/*/*-json.log`, mounted read-only, and keeps a line only when its container has the label `jaypay.logs=stdout`. `backend/Dockerfile` sets that label on every Rust image, and the `labels` option of the `json-file` driver in `compose.yaml` writes it and `com.docker.compose.service` into each line.
- In the cluster the dependency chart replaces the files of the receiver with `/var/log/pods/*/<service>/*.log` for each service that `infra/docker/service-images.yaml` gives `pull_policy: never`. Moving a service to Rust changes that file and nothing else.
- The Collector parses the JSON line into the time, the level and its severity number, the trace and span ids, `target` as the scope name, `message` as the body and the `fields` as attributes, and sets `service.name` and `deployment.environment.name`. A line that is not JSON is stored whole.
- In Compose the Collector runs as `0:0`, with no capability, a read-only root file system and `no-new-privileges`. `check-deploy.py` and `make smoke` allow root only for a container with exactly these settings and one read-only mount of `/var/lib/docker/containers`.
- In the cluster it is a DaemonSet that runs as `10001:10001` with the supplemental group `0`, mounts `/var/log/pods` and `/var/lib/docker/containers` read-only from the node, and its Service has `internalTrafficPolicy: Local`, so the services keep sending OTLP to the same address and reach the Collector of their node.
- The receiver keeps its place in each file in a `file_storage` directory, a tmpfs in Compose and an emptyDir in the cluster.
- `make verify STEPS=charts` runs the Collector image on log files in the Docker and the CRI formats with both configurations and fails when a record misses a field or a Java line is stored.

## What we gave up

- The Collector in Compose runs as root, the one container that does, and reads the log file of every container on the Docker host, those of other projects included, before it drops the lines without the label.
- The hostPath volumes put the Collector pod outside the Pod Security levels `baseline` and `restricted`. No namespace sets a level today.
- A new Collector pod, or the Collector in Compose after a restart, reads the files from their start again, so the lines still on disk are stored a second time.
- The DaemonSet mounts `/var/lib/docker/containers`, where the pod logs of the Docker runtime point. A node of another runtime does not have it, and the pod does not start there until that mount goes.

## When to decide again

When the cloud environments get their Collector with other exporters, when a namespace gets a Pod Security level, or when the last Java image is replaced and no line needs to be told apart.

## Links

- Issue [#9](https://github.com/chrysaor/jaypay-rs/issues/9)
- Owner's decision [chrysaor/JayPay#358](https://github.com/chrysaor/JayPay/issues/358)
- [0003](0003-logs-on-stdout-traces-over-otlp.md)
