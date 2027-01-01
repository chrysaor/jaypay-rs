# CLAUDE.md

Rules for agents working in this repository. Every command runs from the repository root through `make`. Run `make` with no target to list them.

This repository continues https://github.com/chrysaor/JayPay, which is frozen at its release 0.9.0. The decision records, retrospectives and code from before this repository are there. Do not change it from here.

## Layout

`backend/` is one Cargo workspace, `frontend/` the npm workspaces, `infra/docker/` the Compose stack, `infra/terraform/` AWS and `deploy/` the Helm charts and the values of each environment. [CONTRIBUTING.md](CONTRIBUTING.md#commands-and-layout) has the commands of each.

## Goal

A change is finished when the acceptance criteria of its issue hold on `main` and every money state it touches can be traced to its end. The agent chooses the method, the order of work and what to run locally. When it finds a better way than the issue names, it compares the two, picks one and gives the reason in the PR.

## Who decides

| Decision | Who |
| --- | --- |
| The method, the tests, the commits, how the work is split into PRs, and the merge of any other change into `main` or of a backport into a release branch | The agent |
| A [large change](docs/architecture/README.md#how-a-large-change-is-validated), such as a new service, another structure of the ledger or of a payment flow, or a large change of the schema | The owner, on a design before the code and again before the merge |
| A `vX.Y.Z` tag, a release, a change in AWS, the deletion of data | The owner, every time |

- Say at the start whether the issue is a large change. Its design names the states, the invariants, the rollout and the tests that could disprove it. After approval, ask again only about the part that new evidence changes.
- For a large change, put the [issue diagram](docs/architecture/README.md#how-a-large-change-is-validated) in the issue body, get it reviewed and update it before asking for design approval. Planning and development each check the latest diagram against the requirements and resolve omissions before proceeding.
- A confirmation is explicit and in the conversation. Silence, a passed check or an earlier confirmation is none. An agent acts with the account of the owner, so nothing else stops you.
- `main` is the one long-lived branch. Never push to it directly. Every change starts from an issue and reaches it through a PR. Ask for an issue if the task has none.
- Leave the branches, worktrees and uncommitted changes of another agent alone, see [AGENTS.md](AGENTS.md#codex-and-claude).

## Done

Report work as done when all of these hold, and name every check that was skipped:

- Each acceptance criterion of the issue has a test or a recorded run.
- The test of a behaviour was written first and failed before the change. A new test that waits on a processor, Kafka, a scheduler or polling passed five times in a row before the push.
- Every CI check of the PR passed on the commit that is merged. CI runs every step of `make verify`, the gate, on every PR, the backend tests for the crates the PR affects. `main` tests every crate, so look at its run after a merge.
- The Codex review of the PR is answered and no Critical or High finding is open, by the [severity](CONTRIBUTING.md#severity) of this repository. A finding left as it is has its reason in the PR.
- `CHANGELOG.md` says what changed for a user or an operator, or a commit carries `Changelog: none`.
- A decision has a record in `docs/decisions/`. A bug that reached `main`, that `make verify` missed or that took more than one attempt has a retrospective in `docs/retrospectives/`.
- After the merge, the issue has the right state, and the branch and its worktree are gone.

[CONTRIBUTING.md](CONTRIBUTING.md#making-a-change) has the commands, the names of branches, the labels and the milestones. Read [what else to run after a change](CONTRIBUTING.md#what-else-to-run-after-a-change) before the PR, and read [Release Flow](docs/runbooks/release-flow.md) before you prepare a release, backport a fix or correct a published version.

## When to stop

Change the approach after it failed twice. After three approaches failed, stop and show the owner the evidence. Do not weaken a test, a check or a rule to get past it.

## Code rules

- No comments in code or config. Names and tests carry the meaning.
- SOLID, applied with judgment. A trait with one implementation that is not a boundary, and a layer that only passes calls through, are anti-patterns. Delete them.
- Hexagonal dependency direction inside each service: `domain` ← `application` ← `adapter`. `domain` uses neither of the others. `application` talks to the outside only through its inbound and outbound port traits.
- A schema change only goes forward, and the previous release must run on the schema a release leaves. Dropping or renaming a column, narrowing a type or adding NOT NULL to a column that exists is split over releases. See [CONTRIBUTING.md](CONTRIBUTING.md#schema-changes).
- Secrets come from environment variables. The only exception is the AWS membership encryption key at startup. The membership service may read one approved immutable Kubernetes Secret by name and verify its UID and the original writer fixture before database access. See [the review rules](AGENTS.md#environment-variables-and-secrets). Never commit them, never give them defaults. Local values live in `infra/docker/.env`, which git ignores. A name that reads like a secret, such as key, password, secret or token, never gets a literal, not even a fake one in a test, because GitGuardian fails the PR. Generate the value.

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

Code, commit messages, PR descriptions and docs in this repository are written in English. Translate architecture views in `docs/architecture/ko/` and `docs/architecture/ja/`. Write agent guides in English first, then Japanese and Korean. Group documents by purpose under `agent/docs/` and use `.en.md`, `.ja.md` and `.ko.md` for the three versions.
