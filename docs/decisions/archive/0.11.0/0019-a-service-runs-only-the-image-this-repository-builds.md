# 0019. A service runs only the image this repository builds

## Release

0.11.0

## Status

accepted

## Context

`infra/docker/service-images.yaml` let a service run a released Java image by digest, with `pull_policy: missing`, while its Rust version was not written. Since decision [0015](../0.10.0/0015-the-stack-runs-every-service-from-the-rust-images.md) every entry is `pull_policy: never`, and no service pulls an image. `scripts/k8s.sh`, `scripts/promotion.py`, `scripts/check-collector-logs.py`, the `spring-service` chart, the Collector template and several self-test cases still branched on it, see [#66](https://github.com/chrysaor/jaypay-rs/issues/66).

## Options

- Keep the path for a pinned earlier release of the Rust version.
- Delete the path.

## Decision

- The owner chose to delete the path, on 2026-12-02. The owner's reason: no service runs a released image in the local stack, and the path is built again when a pinned earlier release is needed.
- `service-images.yaml` lists the services, each as `image: jaypay/<service>` with `pull_policy: never`, and `scripts/service_images.py` refuses anything else.
- The `spring-service` chart no longer reads the file. The Collector reads the pod logs of every service the file names.
- `make verify STEPS=charts` gives the Collector of Compose the log file of a container without the label and fails when a line of it is stored, which the Java entry of the check did before.

## What we gave up

- The local stack cannot run a released image next to working-tree images without building this path again.

## When to decide again

When a test or a rollout needs one service on an earlier release while the others run the working tree.

## Links

- Issue [#66](https://github.com/chrysaor/jaypay-rs/issues/66)
- Decision [0015](../0.10.0/0015-the-stack-runs-every-service-from-the-rust-images.md)
