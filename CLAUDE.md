# CLAUDE.md

Rules for agents working in this repository. Every command runs from the repository root through `make`. Run `make` with no target to list them.

This repository continues https://github.com/chrysaor/JayPay, which is frozen at its release 0.9.0. The decision records, retrospectives and code from before this repository are there. Do not change it from here.

## Layout

`backend/` is one Cargo workspace, `frontend/` the npm workspaces, `infra/docker/` the Compose stack, `infra/terraform/` AWS and `deploy/` the Helm charts and the values of each environment. [CONTRIBUTING.md](CONTRIBUTING.md#commands-and-layout) has the commands of each.

## The gate

`make verify` is the gate that CI runs. `make verify STEPS="docs backend"` runs a subset. [CONTRIBUTING.md](CONTRIBUTING.md#the-gate) lists its steps.

Do not report work as done until every step of `make verify` passed in CI on the PR. CI runs every step on every pull request. Locally, run the affected scope before you push, open the PR as a draft and work on something else while CI runs; reproduce and fix a failed step locally. [CONTRIBUTING.md](CONTRIBUTING.md#before-a-push-and-while-ci-runs) says what to run. Added a service under `backend/services`, or changed `scripts/` or a file that `scripts/verify/verify-selftest.sh` plants an error in? Run `make verify-selftest` too. CI runs it in four jobs, each with a share of the cases, on every push to `develop` and to a release branch, and on a pull request that changes a file outside `backend/` and `frontend/` other than `CHANGELOG.md`, or one of the files in them that the self-test reads, which `.github/workflows/ci.yml` lists under `selftest_inside`. Run `CHANGELOG_BASE=origin/develop make verify STEPS=changelog` before you push. [CONTRIBUTING.md](CONTRIBUTING.md#what-else-to-run-after-a-change) says what else to run or change after a change of an endpoint, a dependency image, a workload, a memory limit, a port, a Kafka topic or a volume. Read it before the PR.

## Workflow

`master` holds released code. `develop` is the integration branch.

1. Start from an issue. Ask for one if the task has none. Give every new issue at least one label, `bug`, `enhancement`, `documentation`, `test`, `security`, `infra`, `architecture` or `needs-decision`, and the milestone of the release it targets.
2. Branch from `develop` as `feature/<issue>-<short-name>`, for example `feature/12-banking-service`. Make the branch with `gh issue develop <issue> --name feature/<issue>-<short-name> --base develop`, so the issue shows it.
3. Write the failing test first, then the code that makes it pass. Run a new test at least five times before you push when it waits on a processor, Kafka, a scheduler or polling.
4. Add a line to Unreleased in `CHANGELOG.md` that says what changed for a user or an operator, ending with the PR or issue link. Use the `Changelog: none` trailer only for a change nobody outside the repository notices, such as a typo, a CI internal or a test. The format is in `CONTRIBUTING.md`.
5. Run the affected scope of `make verify`.
6. Open the PR against `develop` as a draft. Fill in `.github/pull_request_template.md` and link the issue with `Closes #<issue>`. Give the PR the milestone of its issue and the labels of its issue: the kind, such as `bug` or `infra`, and `release: X.Y.Z`. Do not add `schema`, `contract`, `workload` or `gate` by hand: `pull-request-labels.yml` adds and removes them by the files the PR changes.
7. A large feature or a change of the architecture goes through the three steps of [validation](docs/architecture/README.md#how-a-large-change-is-validated). When the owner asks for a feature, say whether it counts as a large change. Its PR description answers the three steps, and the PR waits for the owner's confirmation in the conversation before the merge, even when every check passes.
8. Once every check of the PR passes, mark it ready with `gh pr ready <pr>`, which starts the Codex review, answer the review, then merge it into `develop` yourself with `gh pr checks <pr> --watch && gh pr merge <pr> --merge --delete-branch`, so that a failed check stops the merge, then delete the local branch and its worktree.
9. Check that the issue is closed after the merge. GitHub closes an issue for `Closes` only on `master`, so `closed-issues.yml` closes the issues a PR merged into `develop` or a release branch names with `Closes #<issue>`, and leaves the ones it names with `Part of #<issue>`. Close the issue yourself when it stayed open, as after a PR from a fork. When a PR is replaced by another, close it and delete its branch.
10. When a PR fixes a bug that reached `develop`, that `make verify` missed, or that took more than one attempt, add a retrospective to `docs/retrospectives/` in the same PR, in the format of [the retrospectives of the earlier repository](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/retrospectives/README.md).
11. When a PR makes a decision, such as picking one of the options an issue names, adding or removing a component, or changing a rule, add a record to `docs/decisions/` in the same PR, in the format of [the decision records of the earlier repository](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md). Record only reasons that the issue, the PR or the owner gave.

Never push to `master` or `develop` directly. Every change reaches them through a PR.

Merging into `master` and creating a `vX.Y.Z` tag need the user's explicit confirmation in the conversation, every time. `master` requires a PR but no approval, so nothing else stops you. Without that confirmation, do not merge into `master` and do not tag.

- Release and hotfix: follow [CONTRIBUTING.md](CONTRIBUTING.md#release-and-hotfix-step-by-step). The merge into `master` and the tag wait for the confirmation above.

## Code rules

- No comments in code or config. Names and tests carry the meaning.
- SOLID, applied with judgment. A trait with one implementation that is not a boundary, and a layer that only passes calls through, are anti-patterns. Delete them.
- Hexagonal dependency direction inside each service: `domain` ← `application` ← `adapter`. `domain` uses neither of the others. `application` talks to the outside only through its inbound and outbound port traits.
- A schema change only goes forward, and the previous release must run on the schema a release leaves. Dropping or renaming a column, narrowing a type or adding NOT NULL to a column that exists is split over releases. See [CONTRIBUTING.md](CONTRIBUTING.md#schema-changes).
- Secrets come from environment variables only. Never commit them, never give them defaults. Local values live in `infra/docker/.env`, which git ignores. A name that reads like a secret, such as key, password, secret or token, never gets a literal, not even a fake one in a test, because GitGuardian fails the PR. Generate the value.

## Documents

- One fact has one home. Link to it instead of writing it again.
- `docs/services.md` holds a short profile of each workload and nothing longer.
- The homes: rules of a request or an answer `docs/api-contract.md`, error codes `docs/errors.md`, states and recovery `docs/flow-states.md`, procedures of an operator `docs/runbooks/`, tests `docs/testing.md`, metrics and logs `docs/observability.md`, limits `docs/limitations.md`.
- `docs/architecture/` holds eight views and their index, and no ninth. A PR that changes what a view describes changes that view and its translations in `ko/` and `ja/` in the same PR. The English file is the original. `make verify STEPS=docs` compares the files, sections, states and links of the three.
- Decision records, retrospectives, `CHANGELOG.md` and `docs/news.md` are history. Do not shorten them.
- Move before you delete, and list in the PR what was deleted without a new home and why.

## Dependencies

- Backend versions live in one place, `[workspace.dependencies]` in `backend/Cargo.toml`. A crate takes a dependency with `workspace = true` and never names a version itself. The toolchain is pinned in `backend/rust-toolchain.toml`.
- After changing `backend/Cargo.toml`, a crate's `Cargo.toml` or any `package.json` under `frontend/`, run `make lock` and commit the changed lock files. Fix a dependency that `make verify STEPS=dependencies` or `STEPS=npm` refuses. An install script in `frontend/npm-packages.json` needs a reason. An `ignore` in `backend/deny.toml` needs a reason and an issue.

## Language

Code, commit messages, PR descriptions and docs in this repository are written in English. The one exception is the translations of the architecture views in `docs/architecture/ko/` and `docs/architecture/ja/`.
