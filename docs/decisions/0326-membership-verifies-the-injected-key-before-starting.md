# 0326. Membership verifies the injected key before starting

## Release

0.24.0 (unreleased)

## Status

proposed

## Context

Membership-service stores encrypted email without a key identifier. A Vault key with the expected length can pass startup and leave existing email unreadable. AWS key delivery must preserve access to those rows during rollout and recovery.

## Options

Keep Vault for deployed environments and rehearse a second source, or change deployed key delivery at the same time as the service startup checks.

## Decision

Rehearse the service changes in isolation. Select AWS explicitly and supply the key and an independent fixture that the original writer encrypted for the intended environment. Verify the fixture before connecting to the database, running migrations, starting workers or serving requests. Reject conflicting settings and fail startup when verification fails. The deployed environments continue to use Vault.

A rollout and its rollback must use the same key bytes and ciphertext format. Provide the fixture independently of the injected key so that replacing the key alone cannot make its verification pass.

## What we gave up

This rehearsal adds a startup check and a fixture to manage. AWS permissions, fixture delivery and recovery with an independently built rollback release still need evidence.

## When to decide again

Review before wiring AWS delivery or changing the application key. Check reads across both versions and recovery of a backup with the retained key.

## Links

- [#1232](https://github.com/chrysaor/jaypay-rs/issues/1232)
