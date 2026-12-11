# 0130. The security jobs run by what changed, behind one gate

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

`security.yml` ran CodeQL for both languages and Trivy on every pull request, so a pull request of a document or of the frontend waited for the analysis of Rust. The findings of the frontend and of the backend were one list. The workflow files were read by actionlint only, which checks their syntax and not what they may be made to do. [#489](https://github.com/chrysaor/jaypay-rs/issues/489) names the change, and the owner approved it on 2026-12-11 after the report on the vulnerability checks.

A branch requires checks by the name of a job. A workflow that a path filter under `on:` skips reports no check, and a pull request then waits for ever for a check its branch requires.

## Options

1. A path filter under `on:` of the workflow, or one workflow for each area.
2. One workflow that always starts, a job that finds what changed, jobs that are skipped by it, and one job that always runs and fails when a job before it failed.

## Decision

Option 2, as the issue names it.

- The job `changes` reads the paths of a pull request with the filter action `ci.yml` uses. On a push to a long-lived branch and on the weekly run it reads nothing and everything is checked.
- CodeQL analyses `javascript-typescript` when `frontend/` changed, `rust` when `backend/` changed and `actions` when `.github/` changed, as one job with a list of languages that `changes` writes. With an empty list the job is skipped.
- Trivy scans the repository once when code, configuration or the scan changed, and `scripts/verify/split_sarif.py` splits its report by path: the findings under `frontend/` are uploaded as `trivy-frontend`, the others as `trivy-backend`. A scan of `frontend/` alone writes its paths from that folder, which code scanning cannot place.
- gitleaks and the dependency review run on every pull request, whatever it changes.
- The job `security` needs every other job, runs always, and passes when `changes` succeeded and each other job succeeded or was skipped. `scripts/verify/security_workflow.py`, which the `actionlint` step runs, fails when a job is missing from what it needs.
- zizmor 1.33.1 runs in the `actionlint` step of `make verify`, from an image pinned by digest, without network. Its rule `self-repository` is off in `.github/zizmor.yml`: it asks for `uses: $/...`, which actionlint 1.7.12, the newest release, refuses.
- `ci.yml` and `release.yml` set up Node without the package cache, which zizmor names as a way to poison what a release builds.
- Dependabot labels its pull requests of cargo `backend` and those of npm `frontend`.

## What we gave up

- A pull request that changes only a document is not analysed by CodeQL and not scanned by Trivy. The push to `develop` after its merge is.
- The frontend check and the release install their packages without a cache, each time from the registry.
- The findings of Trivy that were open under the category `trivy-fs` stay in the list of code scanning until that category is removed by hand, because nothing uploads to it any more.
- The jobs keep their names, so the checks a branch requires today still report. The owner changes the required checks to `security` alone in the settings of the repository. Until then a new job is not required by name.
- One job fails for several reasons, and a reader opens it to see which job before it failed.

## When to decide again

- When actionlint accepts `uses: $/...`: the rule `self-repository` goes on again and `release.yml` uses that syntax.
- When the frontend and the backend are released apart: each may then need a workflow of its own.

## Links

- [#489](https://github.com/chrysaor/jaypay-rs/issues/489)
