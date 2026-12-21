# 0202. Archive decisions by release

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

Number ranges split releases across folders. Java and Rust also use some of the same numbers. [#825](https://github.com/chrysaor/jaypay-rs/issues/825) asks for separate legacy and release indexes.

## Options

1. Continue grouping the oldest decisions in batches of 50.
2. Group Rust decisions by the release recorded in each file and link the Java records at their release tag.

## Decision

Keep unreleased decisions in the [main index](README.md#index). After each release, move its decisions and index rows to `archive/X.Y.Z/` and update links in the same change. Retain filenames, evidence and decision numbers. The [legacy index](archive/legacy/README.md) links to the original Java records at v0.9.0.

This replaces the number ranges in [decision 0159](archive/0.20.0/0159-the-gate-fails-when-the-folder-of-the-recent-decisions-holds-more-than-100-records.md). The limit of 100 records in the main folder stays. The documentation check verifies Rust numbers, releases, index entries and release counts.

## What we gave up

Moving a record changes its path. External links to an old branch path may break. Use a tag or commit when citing a particular version.

## When to decide again

When an unreleased milestone alone approaches the limit or a second project needs its own index.

## Links

- [Archive procedure](README.md#after-a-release)
- [#825](https://github.com/chrysaor/jaypay-rs/issues/825)
