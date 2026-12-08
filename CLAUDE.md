# CLAUDE.md

Rules for agents working in this repository. Every command runs from the repository root through `make`. Run `make` with no target to list them.

This is the Rust version of JayPay. The Java version is frozen at 0.9.0 in https://github.com/chrysaor/JayPay, and its decision records, retrospectives and code are there. Do not change it from here.

## Layout

| Area | Path | Commands |
| --- | --- | --- |
| Backend, Rust, one Cargo workspace, one `Dockerfile` for every service | `backend/` | `make build`, `make test`, `make images`, `make lock` |
| Which image each service runs | `infra/docker/service-images.yaml` | read by Compose, the `dependency` chart and `scripts/verify/service_images.py` |
| Frontend, React, Vite, npm workspaces `apps/web`, `apps/admin`, `packages/*` | `frontend/` | `make build`, `make test`, `make images` |
| Local stack, Docker Compose | `infra/docker/` | `make images`, `make up`, `make smoke`, `make traffic`, `make down` |
| AWS, Terraform | `infra/terraform/` | `make verify STEPS=terraform`, see `infra/terraform/README.md` |
| Kubernetes, Helm charts and values per environment | `deploy/` | `make verify STEPS=charts`, see `deploy/README.md` |

Docker must be running. terraform, actionlint, helm, kubeconform, trivy and gitleaks run from images pinned by digest. cargo-deny runs in the Rust image pinned by digest, from the release archive that `scripts/verify/verify.sh` pins by SHA-256. rustup installs the toolchain that `backend/rust-toolchain.toml` pins the first time cargo runs in `backend/`.

## Service images

Every service runs the image this repository builds from `backend/services`. `infra/docker/service-images.yaml` lists the services, each as `image: jaypay/<service>` with `pull_policy: never`, and accepts nothing else, see decision 0019. Compose extends that file, the Collector template of the `dependency` chart reads it, and `scripts/verify/service_images.py` gives it to the Makefile and the checks.

The bar for a service is the smoke and end-to-end tests, `make smoke`, `make k8s-smoke` and `make e2e`, and the endpoints of `docs/api-contract.md`. The stack runs neither Axon Server nor DynamoDB Local and starts with empty data, see decision 0015.

## The gate

`make verify` runs the `CHANGELOG.md` format check, the check that no migration of the last release changed, the check of `docs/diagrams/`, `docs/services.md`, the README Service table and the volumes of `docs/cluster-state.md` against their sources, the English-only check, the check of `infra/docker/.env.example` and the site environment against `compose.yaml`, the unit tests of `scripts/` and the check of the exceptions in `image-exceptions.json`, terraform fmt and validate, actionlint, the Helm lint and render of every workload with the Kubernetes schema check and the comparison with `compose.yaml`, cargo-deny on `backend/Cargo.lock` with the rules of `backend/deny.toml`, `npm audit` on `frontend/package-lock.json`, the frontend lint, tests and build, and `cargo fmt --check`, `cargo clippy` with every warning an error and `cargo test` in `backend/`. `cargo test` is stopped and the step fails when it is still running after `VERIFY_TEST_DEADLINE` seconds, 2700 when unset and counted after the tests are built, so a test that hangs fails the gate. Before the tests, the step removes the containers of Testcontainers that a killed run left behind, unless `cargo test` or a binary that cargo built is still running on the host. It exits non-zero when any step fails and prints `FAILED: <steps>`. `make verify STEPS="docs backend"` runs a subset. The backend tests of a service with a database start PostgreSQL through Testcontainers, so Docker must be running, and `make verify` and `make test` take the Docker socket from the current `docker context` when `DOCKER_HOST` is unset. CI calls the same target. On a push to `develop`, `.github/workflows/smoke.yml` also runs `make images`, `make up`, `make smoke` and `make down`, and `release.yml` calls it on a push to `release/*` and publishes a release candidate only after it passes. It does not run on pull requests.

Do not report work as done until `make verify` passes. Added a service under `backend/services`, or changed `scripts/` or a file that `scripts/verify/verify-selftest.sh` plants an error in? Run `make verify-selftest` too, which CI runs in the `checks` job. On a PR into `develop`, CI runs the `changelog` step with `CHANGELOG_BASE=origin/develop`, which fails unless the branch adds a line to Unreleased in `CHANGELOG.md` or a commit message ends with the trailer `Changelog: none`. Run `CHANGELOG_BASE=origin/develop make verify STEPS=changelog` before you push. Changed an HTTP endpoint, or a field of its request or response? Change `docs/api-contract.md` in the same PR. Changed the image of a dependency in `infra/docker/compose.yaml`? Run `make dependency-images`, which writes it into `deploy/envs/*/dependency`, and `make scan-third-party-images THIRD_PARTY_IMAGES=<image>`, which fails on a HIGH or CRITICAL finding with a fixed version that `image-exceptions.json` does not accept, see `SECURITY.md`. Changed a workload's environment or `mem_limit` in `infra/docker/compose.yaml`? Change `deploy/envs/local` the same way. Added a workload, changed a memory limit or changed an entry of `infra/docker/service-images.yaml`? Run `make k8s-up` and `make k8s-smoke` before the merge, because a container over its limit swaps on Compose and is killed on Kubernetes. Changed a port, a memory limit, a call between workloads, or a Kafka topic? Run `make diagrams` and update `docs/services.md`. Gave a dependency a volume, or took one away? Change its row in `docs/cluster-state.md`.

## Workflow

`master` holds released code. `develop` is the integration branch.

1. Start from an issue. Ask for one if the task has none. Give every new issue at least one label, `bug`, `enhancement`, `documentation`, `test`, `security`, `infra`, `architecture` or `needs-decision`, and the milestone of the release it targets. Add it to the JayPay project and keep its Status current: Backlog without a milestone or while it waits for a decision, Ready, In Progress when work starts, Review when the PR is open, Verify while it is checked on a running stack, Done after the merge.
2. Branch from `develop` as `feature/<issue>-<short-name>`, for example `feature/12-banking-service`.
3. Write the failing test first, then the code that makes it pass. Run a new test at least five times before you push when it waits on a processor, Kafka, a scheduler or polling.
4. Add a line to Unreleased in `CHANGELOG.md` that says what changed for a user or an operator, ending with the PR or issue link. Use the `Changelog: none` trailer only for a change nobody outside the repository notices, such as a typo, a CI internal or a test. The format is in `CONTRIBUTING.md`.
5. Run `make verify`.
6. Open the PR against `develop`. Fill in `.github/pull_request_template.md` and link the issue with `Closes #<issue>`.
7. Once every check of the PR passes, merge it into `develop` yourself with `gh pr checks <pr> --watch && gh pr merge <pr> --merge --delete-branch`, so that a failed check stops the merge, then delete the local branch and its worktree. A branch whose PR is merged does not stay, on GitHub or in the checkout.
8. Close the issue right after the merge. `Closes` only fires on `master`, so an issue merged into `develop` stays open until you close it. When a PR is replaced by another, close it and delete its branch.
9. When a PR fixes a bug that reached `develop`, that `make verify` missed, or that took more than one attempt, add a retrospective to `docs/retrospectives/` in the same PR, in the format of [the Java version's retrospectives](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/retrospectives/README.md).
10. When a PR makes a decision, such as picking one of the options an issue names, adding or removing a component, or changing a rule, add a record to `docs/decisions/` in the same PR, in the format of [the Java version's decision records](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md). Its Release section names the release it goes into, `X.Y.Z (unreleased)` while it is only on `develop`. Record only reasons that the issue, the PR or the owner gave.

Never push to `master` or `develop` directly. Every change reaches them through a PR.

Merging into `master` and creating a `vX.Y.Z` tag need the user's explicit confirmation in the conversation, every time. `master` requires a PR but no approval, so nothing else stops you. Without that confirmation, do not merge into `master` and do not tag.

- Release: `make release-branch VERSION=X.Y.Z` cuts `release/X.Y.Z` from `develop` with one commit that turns Unreleased in `CHANGELOG.md` into `## [X.Y.Z] - <today>`. It fails when Unreleased is empty. Each push to it builds, scans and publishes `X.Y.Z-rc.<sha>` images of the workloads this repository builds. On the release branch, drop `(unreleased)` from the decision records it brings and from the index in `docs/decisions/README.md`. Open the release PR into `master`. After the user confirms, merge it and tag the merge commit `vX.Y.Z`, which gives `vX.Y.Z` to the digests of the candidate built from the head of the release branch, without building again, and publishes the GitHub Release with that changelog section as its notes. The tag fails when that candidate is missing or the merge commit holds a change it was not built with, see [decision 0065 of the Java version](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0065-release-tag-publishes-the-tested-candidate.md). Then merge the release branch back into `develop`.
- Hotfix: cut `release/X.Y.Z` from `master`, set the `CHANGELOG.md` section in it by hand, because `make release-branch` starts from `develop`, and bring the fix in through a PR from `hotfix/<issue>-<short-name>` into that branch. From there it is a release: each push builds a candidate, the PR into `master` and the tag need the same confirmation, and the branch merges back into `develop`. A tag on a commit that no release branch built fails, because the tag publishes a candidate and builds nothing.

## Code rules

- No comments in code or config. Names and tests carry the meaning.
- SOLID, applied with judgment. A trait with one implementation that is not a boundary, and a layer that only passes calls through, are anti-patterns. Delete them.
- Hexagonal dependency direction inside each service: `domain` ← `application` ← `adapter`. `domain` uses neither of the others. `application` talks to the outside only through its inbound and outbound port traits.
- A schema change only goes forward, and the previous release must run on the schema a release leaves. Nothing reverts a change in a database: a failed release is answered by running the previous application version on the schema as it is, and a wrong change by a new change. Adding a column or a table is safe. Dropping or renaming a column, narrowing a type or adding NOT NULL to a column that exists is split over releases: add in one, remove in a later one. See `CONTRIBUTING.md` and [decision 0041 of the Java version](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0041-schema-changes-only-go-forward.md).
- Secrets come from environment variables only. Never commit them, never give them defaults. Local values live in `infra/docker/.env`, which git ignores. A name that reads like a secret, such as key, password, secret or token, never gets a literal, not even a fake one in a test, because GitGuardian fails the PR. Generate the value.

## Dependencies

- Backend versions live in one place, `[workspace.dependencies]` in `backend/Cargo.toml`. A crate takes a dependency with `workspace = true` and never names a version itself. The toolchain is pinned in `backend/rust-toolchain.toml`.
- After changing `backend/Cargo.toml`, a crate's `Cargo.toml` or any `package.json` under `frontend/`, run `make lock` and commit the changed `backend/Cargo.lock` and `package-lock.json`. `make verify STEPS=dependencies` fails on a crate with an advisory, a yanked or unmaintained crate, a licence that `backend/deny.toml` does not allow, and a source other than crates.io. Fix the dependency. An `ignore` in `backend/deny.toml` needs a reason and an issue.

## Language

Code, commit messages, PR descriptions and docs in this repository are written in English.
