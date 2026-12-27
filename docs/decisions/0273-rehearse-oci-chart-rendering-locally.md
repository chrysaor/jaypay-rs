# 0273. Rehearse OCI chart rendering locally

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

[0045](archive/0.14.0/0045-a-release-candidate-publishes-its-charts-by-version.md) introduced OCI packages for release candidates. The ApplicationSet still renders charts from the Git commit in `chartRevision`. Before moving to OCI sources, check that the package renders the same service objects and that Argo CD can generate manifests with a digest and a separate values commit.

## Options

- Rely on the Git chart checks and compare objects during the first deployment.
- Rehearse package parity and manifest generation locally before any environment change.

## Decision

Run the local rehearsal before proposing the source change. Compare the complete Dev service objects, including image references and access rules, and reuse the Dev promotion checks for projected service identities. Use a fixture to exercise an OCI manifest digest and a separate Git values commit in Argo CD v3.6.7. [OCI sources](https://argo-cd.readthedocs.io/en/release-3.6/user-guide/oci/) and [multiple sources](https://argo-cd.readthedocs.io/en/release-3.6/user-guide/multiple_sources/) document the source format.

## What we gave up

The rehearsal needs Docker and pinned images. The package comparison uses the checked-in Dev values. A cluster rehearsal is still needed to verify sync, admission and availability.

## When to decide again

Before selecting how promoted artifacts and environment values are recorded, or changing any environment ApplicationSet.

## Links

- [#194](https://github.com/chrysaor/jaypay-rs/issues/194)
- [Local OCI chart rehearsal](../../deploy/README.md#local-oci-chart-rehearsal)
- [0155](archive/0.20.0/0155-a-large-feature-or-a-change-of-the-architecture-is-validated-in-three-steps-and-the-owner-confirms-it-before-the-merge.md)
