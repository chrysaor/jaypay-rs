# 0266. Rehearse running image matches offline

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The daily scans begin with release and dependency lists. They cannot tell which version a cluster runs. A single image index can name several platform manifests. Grouping three observations by repository alone gave one target where two platforms needed two.

## Options

- Install an operator to watch workloads. It can observe short jobs but needs permissions and resources for scanning and reports.
- List Pods periodically and use a separate scanner. Snapshots can miss short jobs, but the existing exception policy stays in one place. Test the identity check with synthetic lists before granting access.

## Decision

Choose the offline part of the second option. Compare a simulated Dev inventory with supplied release history, third-party references and platform descriptors. Count unique scan targets by repository, platform and child manifest. Keep ambiguous release matches visible. Print counts only. No scanner or collector runs in this step.

## What we gave up

This comparison trusts the supplied evidence. It cannot establish who collected it, which short-lived Pods it missed, whether a registry attested the child or which vulnerabilities affect it. It grants no exception.

## When to decide again

Before real collection, measure coverage under replacement, compare the cost of both options, and decide access, retention, expiry and delivery to a private destination. Review scan failures, database freshness and notice deduplication separately.

## Links

- [Running images](https://github.com/chrysaor/jaypay-rs/issues/1021) and [trial design](../models/runtime-images.md)
- [Kubernetes image indexes](https://kubernetes.io/docs/concepts/containers/images/#multi-architecture-images-with-image-indexes) and [OCI image index](https://github.com/opencontainers/image-spec/blob/main/image-index.md), reviewed 2026-12-26
