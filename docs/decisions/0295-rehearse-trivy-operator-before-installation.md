# 0295. Rehearse Trivy Operator before installation

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The [offline comparison](0266-rehearse-running-image-matches-offline.md) identified a short job that ran entirely between two Pod snapshots. Trivy Operator watches workload changes and can scan images as they appear. Its reports and scan jobs require a review of cluster permissions and resource use.

## Options

- Build a custom reader to list Dev Pods periodically and send known images to an external scanner.
- Evaluate Trivy Operator for the cluster collection and scanning. Keep the offline checks for release, platform and finding evidence.

## Decision

Evaluate Trivy Operator 0.37.0 with chart 0.39.0 first and defer the custom reader. The [local rehearsal](../runbooks/runtime-image-inventory.md#check-the-inactive-operator-chart) checks the pinned chart and renders inactive values. Each of two renders found three aggregate report-reader roles, 12 custom resource definitions (CRDs), one metrics service and zero operator replicas. The aggregate roles appear even when `rbac.create` is false. They can grant report access to existing readers, so the raw render is blocked from installation.

## What we gave up

This step measures Helm output. Coverage of short jobs, scan costs and effective access to reports still need a cluster trial. Operator reports need independent evidence of the running platform and database freshness.

## When to decide again

Review a profile that excludes the aggregate roles and limits access to reports and scan jobs before an isolated kind trial. Compare instance coverage, resource usage and findings with the existing offline checks. Decide on Dev after measuring the trial and reviewing evidence gaps, exception handling and notice deduplication.

## Links

- [Running images and reviewed trial design (#1021)](https://github.com/chrysaor/jaypay-rs/issues/1021)
- [Trivy Operator 0.37.0](https://github.com/aquasecurity/trivy-operator/releases/tag/v0.37.0)
- [Kubernetes role aggregation](https://kubernetes.io/docs/reference/access-authn-authz/rbac/#aggregated-clusterroles) and [Helm CRD lifecycle](https://helm.sh/docs/chart_best_practices/custom_resource_definitions/)
