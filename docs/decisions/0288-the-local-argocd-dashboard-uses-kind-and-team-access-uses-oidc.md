# 0288. The local Argo CD dashboard uses kind and team access uses OIDC

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

Staff need to see deployment health without using an operator's Kubernetes credentials. The existing Core installation runs reconciliation and the environment repository records approved changes. The upstream CLI can open a temporary dashboard with the local operator's Kubernetes authority. A team endpoint needs its own identity and permission boundary.

## Decision

Provide a manual launcher for the local kind cluster. It checks the pinned CLI, the loopback Kubernetes endpoint the JayPay local and platform ApplicationSets, and their ownership of live Applications before starting the dashboard. The listener stays on loopback and lives for the duration of the process.

Keep the team API server inactive. Prepare separate Dev and Prod Keycloak clients and policies with no default grants. Give approved groups read access to named Applications only. Changes to workloads and access assignments follow reviewed Git. At activation, each environment uses its own restricted server account.

## Tradeoffs

The temporary dashboard grants operator authority to every client that can reach its listener. It requires a trusted single-user host. The team API server adds a service and a Keycloak integration to each environment where it runs. The offline tests can establish what the example policies allow. Live login, session expiry, access revocation and the server's Kubernetes permissions need separate verification.

## When to decide again

Review the results of an isolated team login and rollback rehearsal before proposing activation. Removing team access starts by closing the endpoint and revoking its bindings so Core can continue reconciling.

## Links

- [#1117](https://github.com/chrysaor/jaypay-rs/issues/1117)
- [GitOps deployment guide](../../deploy/README.md#gitops)
