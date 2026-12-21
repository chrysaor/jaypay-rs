# 0135. The self-test runs in four jobs, and not for a line of the changelog alone

## Release

0.19.0

## Status

accepted

## Context

[0105](../0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) runs `make verify-selftest` in the job `checks` when a pull request changes a file outside `backend/` and `frontend/`. Every pull request adds a line to `CHANGELOG.md`, so the self-test ran on nearly every one. On 2026-12-11 it took 20 minutes of the 24 of that job, on a pull request that changed documents alone, while the backend tests ended after 9 to 15 minutes. [#515](https://github.com/chrysaor/jaypay-rs/issues/515) names the change, and the owner approved it on 2026-12-11.

The self-test edits sentences of the documents and expects a check to fail, so a change of a document can break it.

## Options

1. Run the self-test only when `scripts/verify/` or a workflow changes.
2. Run it in several jobs at once, and leave `CHANGELOG.md` out of what starts it.

## Decision

Option 2.

- `SELFTEST_SHARE=k/n` makes `verify-selftest.sh` run every n-th case that calls `verify.sh`, starting at the k-th. Without it every case runs, as `make verify-selftest` does on a developer machine.
- A case that runs a command of its own, such as a release of the changelog or a migration in a planted repository, runs in every share, because such cases build on the files the one before left.
- `ci.yml` runs four shares as the jobs `selftest-shares`, and the job `selftest` passes when all of them passed or were skipped. The job `checks` runs the gate steps alone.
- A pull request whose only change outside `backend/` and `frontend/` is `CHANGELOG.md` starts no self-test.
- `copy_repo` copies the repository with one `tar` instead of one `cp` for each file. A share copies the repository for the cases it skips too, and on 2026-12-11 that copy took 16 of the 21 minutes of one share on the development machine. With `tar` the same share took 6 minutes.
- `scripts/verify/ci_workflow.py` fails when the workflow does not run every share from 1 to n.

## What we gave up

- Every share copies the repository for every case, also for the cases it skips, and runs the cases with a command of their own. Four jobs spend more minutes together than one did.
- A case that depends on what a case of `verify.sh` before it left would pass in one job and fail in a share. None was found, and nothing checks it.
- A change of `CHANGELOG.md` alone is not self-tested on the pull request, although the self-test has cases for the format of the changelog. The push to `develop` runs it.
- The share of a case changes when a case is added before it.

## When to decide again

- When the longest share takes more than the backend tests again.
- When a case fails in a share and passes alone.

## Links

- [#515](https://github.com/chrysaor/jaypay-rs/issues/515)
- [0105](../0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md)
