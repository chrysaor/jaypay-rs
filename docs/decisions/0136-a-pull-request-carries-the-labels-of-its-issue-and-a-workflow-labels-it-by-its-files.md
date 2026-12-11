# 0136. A pull request carries the labels of its issue, and a workflow labels it by its files

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

An issue carries a kind, a milestone and the label of its release. A pull request carried none of them, so the list of pull requests did not show which release a change goes into or what it touches. Whether a release holds a change of a schema, of a contract or of a workload was found only by opening each pull request. The owner asked on 2026-12-11 how labels on pull requests should be run and chose the proposal of [#517](https://github.com/chrysaor/jaypay-rs/issues/517).

## Options

1. A person labels every pull request by hand.
2. A pull request takes the labels of its issue, and a workflow adds labels by the files it changes.
3. Labels for a status, a size or a priority as well.

## Decision

Option 2.

- A pull request carries the milestone of its issue, the kind of its issue and `release: X.Y.Z`. The branch is made with `gh issue develop`, so the issue shows it.
- `.github/workflows/pull-request-labels.yml` adds `schema`, `contract`, `workload` and `gate` by the paths in `scripts/verify/pull_request_labels.py`, and removes one of the four when no file of the pull request names it any longer.
- The workflow checks out the base of the pull request and reads the list of changed files, so it runs no code of the pull request. Its token writes pull requests and nothing else.

## What we gave up

- The labels of the issue are copied by a person, and nothing fails when they are missing.
- A pull request from a fork gets no label, because its token does not write.
- A path decides, not the meaning: a change of a comment in a workflow is labelled `gate`.
- No label tells a status, a size or a priority, and none feeds release notes, which come from `CHANGELOG.md`.

## When to decide again

- When a release is cut and a pull request without its labels is found in it.
- When a fifth kind of change needs the same attention before a merge.

## Links

- [#517](https://github.com/chrysaor/jaypay-rs/issues/517)
