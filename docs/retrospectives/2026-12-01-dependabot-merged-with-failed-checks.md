# Three Dependabot PRs merged with failed checks

## What happened

Minutes after the first push of this repository, Dependabot opened its PRs, and #3, #4 and #5 merged into `develop` on their own while `checks` and `dependency-review` had failed on each of them. #3 moved ClickHouse to a new version in `infra/docker/compose.yaml` and left `deploy/envs/platform/dependency/clickhouse.yaml` on the old one, so `make verify STEPS=charts` failed on `develop`. It was found by reading the run list after the first CI run.

## Cause

`dependabot-auto-merge.yml` ran `gh pr merge --auto`. Auto-merge waits for the checks that a branch protection requires and for nothing else. The Java repository protects `develop` with required checks, so the same workflow waited there. This repository was new and had no branch protection, so the merge happened at once.

## Why the checks missed it

The workflow was copied from the Java repository with the rest of the tree, and what made it safe was a repository setting that a copy of the files does not carry. `make verify` and the first push were checked on the local stack, where no Dependabot PR exists. The same kind of gap let a release PR merge with a failed secret scan in the Java version: a merge that printed the checks instead of depending on them.

`dependency-review` fails on every PR here for a separate reason: the dependency graph of the repository is off. That is a repository setting and is left to the owner.

## Fix

[#8](https://github.com/chrysaor/jaypay-rs/pull/8) replaces `gh pr merge --auto` with `scripts/merge_when_checks_pass.py`, which reads the checks of the PR, waits while one runs, merges the head it was started for when every other check passed or was skipped, and leaves the PR open on a failure, a cancelled check, an unknown state or a timeout. It also moves ClickHouse in the chart values to the version Compose runs.

## What changed so it is caught next time

- The merge no longer depends on a repository setting. `scripts/test_merge_when_checks_pass.py` covers a failed, a cancelled, an unfinished and a missing check, and runs in the `scripts` step of `make verify`.
- A Dependabot PR that changes an image in Compose and not in the chart values now stays open with a failed `charts` step until a person brings the two together.
