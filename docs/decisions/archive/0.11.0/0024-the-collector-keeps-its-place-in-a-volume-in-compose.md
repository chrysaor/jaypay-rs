# 0024. The Collector keeps its place in a volume in Compose

## Release

0.11.0

## Status

accepted

## Context

Decision [0004](../0.10.0/0004-collector-reads-the-stdout-of-rust-services.md) kept the `file_storage` directory of the `file_log` receiver in a tmpfs in Compose and an emptyDir in the cluster, and gave up that a new Collector pod, or the Collector in Compose after a restart, stores the lines still on disk a second time. [#72](https://github.com/chrysaor/jaypay-rs/issues/72) asks to store each line once across a restart: keep the directory, or start at the end of each file and accept the gap.

## Options

- Keep the directory across restarts.
- Start at the end of each file and lose the lines written while the Collector was down.

## Decision

- In Compose `/var/lib/otelcol` is the named volume `otel-collector-state`. The Collector goes on where it stopped after a restart and after `make down` and `make up`.
- In the cluster the directory stays an emptyDir. It outlives a restart of the Collector container, and a new pod starts with an empty one.
- `check-deploy.py` and `make smoke` allow the root container of Compose exactly this volume next to the read-only mount of the Docker logs, and `check-deploy.py` takes the volume for the emptyDir of the cluster.
- The receiver still starts at the beginning of a file it has not seen, so no line is lost.

## What we gave up

- A new Collector pod in the cluster, after a rollout or on a new node, still stores the lines on disk a second time. Keeping the directory on the node needs a hostPath that the user `10001` can write, and the kubelet creates such a directory for root, so a container that runs as root would have to prepare it, which `make k8s-smoke` forbids.

## When to decide again

When the cloud environments get their Collector, or when a root init container is allowed in the cluster.

## Links

- Issue [#72](https://github.com/chrysaor/jaypay-rs/issues/72)
- Decision [0004](../0.10.0/0004-collector-reads-the-stdout-of-rust-services.md)
