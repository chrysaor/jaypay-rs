# 0274. Review the architecture diagram in the issue

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

A current architecture view describes the branch as it exists. People planning a large change also need to see which paths the proposal adds, changes or removes before work starts.

## Options

- Leave diagrams to the PR and published architecture views.
- Keep a reviewed design diagram in the issue where the work is planned.

## Decision

The owner chose the issue body. The [large change procedure](../architecture/README.md#how-a-large-change-is-validated) defines how to review, revise and check the diagram. The two owner confirmations in [0155](archive/0.20.0/0155-a-large-feature-or-a-change-of-the-architecture-is-validated-in-three-steps-and-the-owner-confirms-it-before-the-merge.md) still apply.

## What we gave up

The author maintains the diagram as the design evolves. Routine changes need no diagram.

## When to decide again

When a single issue can no longer keep its current design and review history easy to find.

## Links

- [#1091](https://github.com/chrysaor/jaypay-rs/issues/1091)
- [The deployment paths in #194](https://github.com/chrysaor/jaypay-rs/issues/194)
