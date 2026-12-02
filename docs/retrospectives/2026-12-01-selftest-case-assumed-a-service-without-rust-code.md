# A self-test case assumed that banking-service has no Rust code

## What happened

The `checks` job of [#52](https://github.com/chrysaor/jaypay-rs/pull/52), which adds banking-service in Rust, failed in `make verify-selftest` with `1 self-test case(s) failed`. `make verify` had passed on the branch. The merge waited for the checks, so nothing reached `develop`.

## Cause

One case of `scripts/verify-selftest.sh` rewrites `infra/docker/service-images.yaml` in a copy of the repository so that banking-service is built here instead of pulled, and expects the `docs` step to fail with `banking-service is built in this repository`. `scripts/check-docs.py` prints that line only when `backend/services/<name>` holds no Rust code. The case relied on banking-service being a service without Rust code, and #52 added that code. The `docs` step still failed on the planted change, with other lines, so the case found the line it looks for missing.

## Why the checks missed it

`make verify` does not run the self-test, and the branch was pushed after `make verify` alone. The PR before it, which added membership-service, did not touch the service the case names, so the same habit passed there.

## Fix

[#52](https://github.com/chrysaor/jaypay-rs/pull/52) points the case at money-query-service and removes `backend/services/money-query-service` from the copy before the step runs, so the case holds whether or not that service has Rust code.

## What changed so it is caught next time

- The case no longer depends on which services are written in Rust.
- `CLAUDE.md` says to run `make verify-selftest` after adding a service under `backend/services` or changing what the self-test plants an error in.
