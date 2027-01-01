# 0328. Membership reads one named key at startup

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

Membership must verify that the key can read existing member data before opening the database. The injected key rehearsal tested that verification. The AWS design needs to keep the key outside the general Secret namespace without moving the service or changing service identity.

## Options

Move the membership service into the key namespace, copy the key into the existing service namespace, or read a named Secret in the protected namespace.

## Decision

Keep the service in its existing namespace. Allow the named Kubernetes API read only for the AWS membership encryption key with explicit provider selection. Require the approved immutable Secret UID and the independent fixture from the original writer before opening the database. See the membership service configuration in [services](../services.md#membership-service).

## What we gave up

Cold starts depend on the Kubernetes API. The application grant remains effective while its ServiceAccount can authenticate. Rollout depends on isolating ESO and authorizing only the approved membership workload to use this identity. Deployment configurations still select Vault.

## When to decide again

Before enabling the provider, prove the approved workload admission and denied identity uses, two running service replicas, and recovery against an independently built compatible release. Preserve the approved Secret during the rollback window. If it is lost, keep writes fenced while restoring the pinned source version and approving the new UID. Verify existing rows with a read-only check before resuming writes.

## Links

- [#1232](https://github.com/chrysaor/jaypay-rs/issues/1232)
- [0326](0326-membership-verifies-the-injected-key-before-starting.md)
