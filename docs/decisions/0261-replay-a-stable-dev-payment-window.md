# 0261. Replay a stable Dev payment window

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

Dev discovers payment metrics by DNS. An address can move to another Pod. The traffic Service can also retain an endpoint during termination. A stage plan and matching totals alone cannot show that Prometheus saw every replica of each revision.

## Options

- Compare IP addresses once. This costs little but misses address reuse and gaps.
- Install a continuous watcher. It would need cluster access, retention and a way to recover lost watch events.
- Replay simulated Kubernetes and Prometheus responses for one stable window. This tests the join without granting access. It cannot prove the history of a real deployment.

## Decision

Use the third option for the Dev rehearsal. Check the payment Pod and traffic EndpointSlice lists and the supplied watch intervals. Require a new window after any change or interruption. Bind each Pod to the planned revision, image index and running platform manifest. Check the timestamps of the rollout scrape and request counter for each address. Preserve the financial stop before checking coverage. Use the existing stage verdicts and thresholds.

## Validation

Replay a three-minute two-revision fixture. Remove a scrape, change a digest, reuse an address, interrupt a watch and terminate an endpoint. Each must hold. A reported financial discrepancy must stop the rehearsal even if a scrape is missing.

## What we gave up

This conservative check may reject a healthy replacement, scrape jitter or a new metric series. Samples at ten-second intervals cannot prove continuous observation or assign payments to a revision. The replay trusts the submitted source boundaries. It cannot authenticate a release or a cluster.

## When to decide again

Before live collection, review least privilege, clocks, source identity, watch recovery, platform evidence, retention and the independent attribution of logical payments. A rehearsal never moves traffic.

## Links

- [Payment evidence](https://github.com/chrysaor/jaypay-rs/issues/788) and [Dev rehearsal](../runbooks/rollout-dev.md)
- Kubernetes [watch history](https://kubernetes.io/docs/reference/using-api/api-concepts/#efficient-detection-of-changes), [endpoint conditions](https://kubernetes.io/docs/concepts/services-networking/endpoint-slices/#conditions) and [image indexes](https://kubernetes.io/docs/concepts/containers/images/#multi-architecture-images-with-image-indexes), reviewed 2026-12-26
- Prometheus [range vectors](https://prometheus.io/docs/prometheus/latest/querying/basics/#range-vector-selectors), reviewed 2026-12-26
