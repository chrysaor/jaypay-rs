# 0152. The gate checks the path filter of the security workflow against pull requests of one part

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

Decision [0130](0130-the-security-jobs-run-by-what-changed-behind-one-gate.md) made the jobs of `security.yml` run by what a pull request changed, behind the one gate `security`. [#489](https://github.com/chrysaor/jaypay-rs/issues/489) is done when a pull request that changes only `frontend/` skips the Rust jobs and passes the gate, one that changes only `backend/` skips the frontend jobs, the weekly run runs all of them, and `make verify-selftest` covers the filter. After 0130 the self-test covered what the gate needs, but not the path filter of the job `changes`, so a pattern that reads the wrong folder passed `make verify`.

## Options

Only one option was recorded: the check the gate already runs on `security.yml` also reads its path filter.

## Decision

- `scripts/verify/security_workflow.py`, in the `actionlint` step of `make verify`, reads the filters of the job `changes` and matches them against four pull requests of one path each: a file under `frontend/`, one under `backend/`, one under `.github/workflows/` and a document. It fails when a filter runs for a pull request that is not of its part, and when a filter of that part does not run.
- The self-test plants a pattern of `frontend/` into the filter of the backend, and a run on a push that does not analyse every language, and expects the `actionlint` step to fail on each.

## What we gave up

- The four paths and the filters they run are written in the script. A new filter of `security.yml` is expected not to run for any of them until the script names it.
- The script matches the patterns with its own reading of `*` and `**`, not with the filter action, so a pattern that uses more of its syntax is read wrong.

## When to decide again

- When a filter of `security.yml` needs a pattern other than `*` and `**`.

## Links

- [#489](https://github.com/chrysaor/jaypay-rs/issues/489)
- [0130](0130-the-security-jobs-run-by-what-changed-behind-one-gate.md)
