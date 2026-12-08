# 0105. CI runs the self-test when the checks can change, and the backend tests in three jobs

## Release

0.16.0 (unreleased)

## Status

accepted

## Context

Every pull request waited for `checks`, about 29 minutes, and one that changed Rust code for `backend`, about 31 minutes. In `checks` most of the time was `make verify-selftest`, which plants errors and proves that the gate fails on each. In `backend`, 24 of the 31 minutes were the tests, one package after the other: payment-service 7.7 minutes, money-service 4.9, remittance-service 3.6, banking-service 2.8, event-flow-service 2.0 and the rest 3. Pull requests that touch `CHANGELOG.md` merge one at a time, so the wait is paid once for each.

[#418](https://github.com/chrysaor/jaypay-rs/issues/418) takes the two changes out of [#396](https://github.com/chrysaor/jaypay-rs/issues/396).

## Decision

- On a pull request, `checks` runs `make verify-selftest` only when the pull request changes a file outside `backend/` and `frontend/`, or one of the files in them that `verify-selftest.sh` reads, listed in `ci.yml` under `selftest_inside`. A push to `master`, `develop` or a release branch always runs it.
- The backend tests run in three jobs of a matrix: payment-service; remittance-service, banking-service and event-flow-service; and every other package, which is named by excluding the first two lists. The last job also runs `cargo fmt` and `cargo clippy` on the whole workspace. `verify.sh` takes the lists in `VERIFY_BACKEND_PACKAGES` and `VERIFY_BACKEND_EXCLUDE`, and without them `make verify STEPS=backend` is what it was.
- The job `backend` stays the required check. It passes when the three jobs passed or were skipped.
- `scripts/verify/ci_workflow.py`, which the self-test runs, fails when a package is in two parts or in none, and when the self-test reads a file under `backend/` or `frontend/` that the filter does not name.

## What we gave up

- A pull request that changes only Rust or site code can break a case of the self-test in a way the filter does not see. It shows on the push to `develop`, after the merge.
- Each of the three jobs compiles the dependencies of its packages, so the three use more machine time than the one did.
- The list of the parts is by hand. A package that grows slow makes its job the longest until someone moves it.
