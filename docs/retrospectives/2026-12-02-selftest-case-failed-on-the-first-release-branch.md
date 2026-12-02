# A self-test case failed on the first release branch

## What happened

The CI run of `release/0.10.0` failed in `make verify-selftest` with `FAIL changelog (exit 1, wanted pass)` and `CHANGELOG.md:7: [0.10.0] is dated before [0.2.0] below it`. The merge of the release and its tag were tied to the checks and did not run.

## Cause

The case appends two planted releases, `[0.2.0]` and `[0.1.0]`, to the `CHANGELOG.md` of a copy of the repository and expects the changelog check to pass. It dated them 2099. `develop` has no release section, so nothing stood above the planted ones. The release branch has `## [0.10.0] - 2026-12-02` above them, and the check refuses a release that is dated before the one below it.

## Why the checks missed it

`make verify-selftest` ran on `develop` and on every feature branch, where `CHANGELOG.md` has only Unreleased. 0.10.0 is the first release of this repository, so no branch with a release section had run the self-test before.

## Fix

The planted releases are dated 2001, before any release this repository can have.

## What changed so it is caught next time

Nothing new catches it earlier. From 0.10.0 on, `develop` holds a release section after the release branch is merged back, so the self-test runs with a real release above the planted ones on every branch.
