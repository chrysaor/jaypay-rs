# 0294. A pull request tests the services it affects, and main tests all

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

Decision [0151](archive/0.19.0/0151-ci-runs-the-whole-gate-on-every-pull-request-and-an-agent-runs-the-affected-scope.md) had CI test the whole backend on every pull request. The backend has eleven services since, and its tests take eight jobs of up to 20 minutes, also for a change of one service nobody else uses, or of a document. An image of one service compiled all eleven, and no target of `make` built, tested or packed one service. The owner decided on 2026-12-29 that a service can be built on its own, that a pull request tests what it affects, and that `main` keeps testing everything, [#1152](https://github.com/chrysaor/jaypay-rs/issues/1152).

## Options

- Keep the whole backend on every pull request, and split it into more jobs. A small change still waits for the longest one, and each job compiles again.
- One workflow and a list of paths for each service. The list is kept by hand and goes stale when a service starts to use another one in its tests.
- Read from Cargo and from the sources which crates a change affects, as `make verify STEPS=backend` already does on a machine.

## Decision

- The job `changes` of `ci.yml` asks `scripts/verify/affected_crates.py` which crates the pull request affects: the crates it changes, every crate that depends on them, also only in its tests, and every crate whose sources name a changed file. The eight jobs keep their names. Each tests its own crates among those, and ends at once when there are none, so a check is never missing from a pull request.
- All crates are tested when the change touches a file of the workspace such as `Cargo.lock`, a rule of the tests such as `verify.sh` or `ci.yml`, or a path the script cannot place. An answer that was lost fails the job and is not read as "nothing changed".
- A push to `main` or to a release branch, and a pull request into a release branch, test all crates. `scripts/verify/ci_workflow.py` fails when the workflow says otherwise.
- `make build`, `make test` and `make image` take `SERVICE=<name>`. `make image` hands the crate to the Dockerfile as `CRATES`, which then compiles that service and what it uses. `make images` and the images of a release leave it empty and share one build of the workspace.

## What we gave up

- A fault that a change causes in a crate the rule does not select shows on `main` and no longer on the pull request. The rule sees a dependency in Cargo and a path that the sources name in one piece. It does not see a path put together from parts. Whoever merges looks at the run of `main`.
- money-service, payment-service, banking-service and remittance-service use each other in their tests, so a change of one of them still runs most jobs.
- Cargo may choose other features of a dependency for one crate than for the workspace. The image of `make image` is for a machine, and a release never ships it.

## When to decide again

When a fault reaches `main` that the whole backend would have caught on its pull request.
