# 0269. Rehearse proven service identity in Compose

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

Kubernetes proves service identity with projected service account tokens. The default Compose stack trusts the name in a request, leaving the proven-mode boundary unexercised there.

## Options

- Keep proving service identity on Kubernetes and retain declared identity in Compose.
- Add a Compose-only issuer and an opt-in overlay that uses the existing proven-mode guard.

## Decision

Prepare an opt-in overlay for a separate local Compose project. Use the existing guard and caller rules with an isolated issuer, a public plan of workload audiences, and short-lived tokens scoped to the receiving service. Keep the issuer's authority in its own volume and give each workload a read-only mount of its own credentials. Replace the authority in a fresh project and retain the old project data. The default Compose entry point continues to use declared identity.

## What we gave up

The rehearsal trusts the Docker host and the issuer. Authority replacement requires a fresh project and new credentials.

## When to decide again

Before enabling the overlay for a whole stack, verify gateway and direct service calls, refusals, renewal after restart and rollback with live local evidence.

## Links

- [Issue #1076](https://github.com/chrysaor/jaypay-rs/issues/1076)
- [Compose identity runbook](../runbooks/compose-identity.md)
