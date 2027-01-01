# Contributing

Everything runs from the repository root through `make`. You need Docker, rustup, Node 24 and Python 3. rustup installs the toolchain that `backend/rust-toolchain.toml` pins the first time cargo runs in `backend/`. Run `make` to list the targets.

## How it is built

One maintainer develops JayPay with coding agents. The agents follow the rules in [CLAUDE.md](CLAUDE.md), and the maintainer decides what to build, answers the open decisions and confirms every release.

- Every change starts from an issue. An agent branches from `main`, writes the failing test first, and opens a pull request that names the issue.
- `make verify` is the one gate, and CI runs every step of it on every pull request, the backend tests for the affected crates. `main` and the release branches test every crate. Work is done once every step passed in CI. An agent runs the affected scope before a push and leaves the whole gate to CI, see [Before a push and while CI runs](#before-a-push-and-while-ci-runs).
- On every push to `main` and to a release branch, CI also starts the Compose stack and runs `make smoke`, and `release.yml` publishes images only after that smoke passed.
- An agent chooses how to do the work and merges its pull request into `main` once CI passes and the review is answered. A large change needs the maintainer's confirmation of its design before the code and of the result before the merge. Tagging and publishing a release need the maintainer's confirmation every time.
- A pull request that makes a decision adds a record to `docs/decisions/`, and a bug that reached `main` or took more than one attempt gets a retrospective in `docs/retrospectives/`. The records from before this repository are in the [decisions](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md) and [retrospectives](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/retrospectives/README.md).

## Commands and layout

Every command runs from the repository root. Run `make` to list all of them.

| Command | What it does |
| --- | --- |
| `make build`, `make test` | Builds and tests the Cargo workspace in `backend/` and the frontend |
| `make build SERVICE=<name>`, `make test SERVICE=<name>` | Builds or tests one service of the backend and what it uses. Another name is refused with the list of the services |
| `make verify` | Runs the gate that CI runs: `changelog migrations docs english env scripts models terraform actionlint charts dependencies npm frontend backend`. `make verify STEPS="docs backend"` runs only the named steps. The `backend` step tests only the affected crates, `VERIFY_BACKEND=all` all of them |
| `make verify-selftest` | Plants errors and proves that the gate fails on each of them |
| `make e2e` | Gives the demo shop an API key, then drives the sites of the running stack in a browser, with a payment on the shop |
| `make zap` | Runs the OWASP ZAP baseline scan on the six sites of the running stack and fails on a finding that `zap-baseline.json` does not accept, see [SECURITY.md](SECURITY.md#stack-findings) |
| `make coverage` | Prints the line coverage of the frontend tests |
| `make scan`, `make scan-images`, `make scan-third-party-images` | Runs the Trivy and gitleaks scans, the Trivy image scan of the images this repository builds, or of the third-party images the stacks run, see [SECURITY.md](SECURITY.md#image-findings) |
| `make lock` | Refreshes `backend/Cargo.lock` and `frontend/package-lock.json` after a version change |
| `make diagrams` | Regenerates `docs/diagrams/*.svg` after a change to the calls, `compose.yaml` or `service-images.yaml` |
| `make identity-plan` | Writes `infra/docker/compose-identity/plan.json` again after a workload of `compose.yaml` gained or lost a `SERVICE_*_URL`, see [service identity in Compose](docs/runbooks/compose-identity.md) |
| `make terraform-docs` | Writes the table of inputs and outputs in the `README.md` of each Terraform module again, after a change of a variable or an output |
| `make release-branch VERSION=X.Y.Z` | Cuts `release/X.Y.Z` from `origin/main` |

Docker must be running for `make verify`. The terraform, terraform-docs, actionlint, Helm, kubeconform, Trivy and gitleaks checks run from images pinned by digest, and cargo-deny from a release archive pinned by SHA-256 in a pinned Rust image, so you install none of them.

| Path | What it holds |
| --- | --- |
| `backend/` | Cargo workspace: the Rust services and the crates they share, on the toolchain of `rust-toolchain.toml`. It holds the nine services in `services/`, the crate every service shares, `libs/common`, the crate of the typed public ids, `libs/id`, and the crate that takes a business day in the configured time zone and knows the days the banks are open, `libs/business-zone`. The services take the outbox, the inbox, the deadlines, the sagas and the event store on PostgreSQL from the crate [outlast](https://github.com/chrysaor/outlast) on crates.io, at the version `backend/Cargo.toml` names |
| `frontend/` | npm workspace with the three sites and their shared packages, see [frontend/README.md](frontend/README.md) |
| `infra/docker/` | `compose.yaml`, `service-images.yaml` and the configuration of every container, see [infra/docker/README.md](infra/docker/README.md) |
| `infra/terraform/` | The Terraform modules and examples, see [infra/terraform/README.md](infra/terraform/README.md) |
| `deploy/` | Helm charts and the values of every workload per environment, see [deploy/README.md](deploy/README.md) |
| `scripts/verify/` | `verify.sh`, its self-test and the checks that `make verify` runs |
| `scripts/stack/` | What starts, seeds, checks, drives and reads the Compose stack |
| `scripts/cluster/` | What starts and checks a cluster |
| `scripts/release/` | Release candidates, promotion, the charts and the merge of a Dependabot PR |
| `docs/` | The documents that [docs/README.md](docs/README.md) lists |

`main` is the one long-lived branch. A change goes from `feature/<issue>-<name>` through a pull request into `main`. A release is cut from it as `release/X.Y.Z` and gets the tag `vX.Y.Z`, which publishes the images this repository builds to `ghcr.io/chrysaor/jaypay-rs-<name>` and creates the GitHub Release. [CONTRIBUTING.md](CONTRIBUTING.md) has the branch table and the steps for a change.

| Area | Path | Commands |
| --- | --- | --- |
| Backend, Rust, one Cargo workspace, one `Dockerfile` for every service | `backend/` | `make build`, `make test`, `make images`, `make lock` |
| Which image each service runs | `infra/docker/service-images.yaml` | read by Compose, the `dependency` chart and `scripts/verify/service_images.py` |
| Frontend, React, Vite, npm workspaces `apps/web`, `apps/admin`, `packages/*` | `frontend/` | `make build`, `make test`, `make images` |
| Local stack, Docker Compose | `infra/docker/` | `make images`, `make up`, `make smoke`, `make traffic`, `make down` |
| AWS, Terraform | `infra/terraform/` | `make verify STEPS=terraform`, see `infra/terraform/README.md` |
| Kubernetes, Helm charts and values per environment | `deploy/` | `make verify STEPS=charts`, see `deploy/README.md` |

## Branches

| Branch | Role |
| --- | --- |
| `main` | The one long-lived branch and the default branch. Every PR targets it, except a backport. It can always be released, so an unfinished feature is merged turned off. |
| `feature/<issue>-<short-name>` | One issue. Branches from `main`, merges into `main`. |
| `hotfix/<issue>-<short-name>` | Urgent fix. Branches from `main`, merges into `main`, and reaches a release as a backport. |
| `release/X.Y.Z` | Release candidate. Cut from `main`, or from the tag of the release it corrects. The tag `vX.Y.Z` is on its tip, and it is never merged back. |
| `backport/X.Y.Z-<issue>` | A fix that is on `main` already, picked into `release/X.Y.Z` through a PR. |

[docs/runbooks/release-flow.md](docs/runbooks/release-flow.md) has the steps. Nobody pushes to `main` directly; every change goes through a PR. `main` requires a PR but no approval, because the repository owner opens the PRs and cannot approve their own.

Who merges:

- Into `main`: an agent merges once CI passes, the review is answered and no Critical or High finding is open. A [large change](docs/architecture/README.md#how-a-large-change-is-validated) waits for the confirmation of the owner.
- Dependabot PRs into `main`: patch and minor updates merge by themselves once the required checks pass. Major updates wait for a person.
- Into `release/X.Y.Z`: a backport, once its checks pass and the review is answered.
- Every `vX.Y.Z` tag and every release: an agent acts only after the owner confirms explicitly in the conversation.

## Making a change

1. Open an issue, or pick one. A new issue gets at least one label (`bug`, `enhancement`, `documentation`, `test`, `security`, `infra`, `architecture` or `needs-decision`) and the milestone of the release it targets.
2. `gh issue develop <issue> --name feature/<issue>-<short-name> --base main`, which makes the branch and shows it on the issue, then `git fetch` and `git switch feature/<issue>-<short-name>`
3. For a large change, complete the [issue diagram and review](docs/architecture/README.md#how-a-large-change-is-validated) before design approval. Write a failing test, then make it pass.
4. Add a line to Unreleased in `CHANGELOG.md`, see [Changelog](#changelog). A PR that makes a decision also adds a record to `docs/decisions/` that names the release it goes into, in [this format](docs/decisions/README.md#format). A bug that reached `main`, that `make verify` missed or that took more than one attempt adds a retrospective to `docs/retrospectives/`.
5. Run the affected scope, see [Before a push and while CI runs](#before-a-push-and-while-ci-runs). `make verify` prints `FAILED: <steps>` when something breaks. Its `charts` step renders every workload in `deploy/envs` and fails when `deploy/envs/local` and `infra/docker/compose.yaml` disagree, so a change to a workload's environment or `mem_limit` in one needs the same change in the other. It also fails when a service or job of `compose.yaml` is `declared` or when the tokens the Compose stack issues differ from the services a workload calls.
6. Open a PR against `main` as a draft with the template filled in and `Closes #<issue>`. Give it the milestone and the labels of its issue, see [Labels of a pull request](#labels-of-a-pull-request).
7. Once every check passes, mark the PR ready, which starts the Codex review, and answer the review. Do not merge while a Critical or High finding is open. Merge with `gh pr checks <pr> --watch && gh pr merge <pr> --merge`, so that a failed check stops the merge. Once the PR reads `MERGED`, delete its branch and its worktree.
8. GitHub closes the issue that a PR merged into `main` names with `Closes #<issue>`. A PR that is one of several for an issue says `Part of #<issue>`, which closes nothing, and so does a backport. Close the issue yourself when it stayed open. Close a PR that another one replaces, and delete its branch. Closed means that the code is merged, and the milestone says which release holds it.

## Schema changes

A schema change only goes forward, and the previous release must run on the schema a release leaves. Nothing reverts a change in a database: a failed release is answered by running the previous application version on the schema as it is, and a wrong change by a new change. Adding a column or a table is safe. Dropping or renaming a column, narrowing a type or adding NOT NULL to a column that exists is split over releases: add in one, remove in a later one. See `CONTRIBUTING.md` and [decision 0041 of the earlier repository](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0041-schema-changes-only-go-forward.md).

The application goes back, the database only goes forward. A change that reached a database is never reverted: dropped data does not return, and data written since would be lost. When a release fails, the previous application version runs again on the schema as it is. A wrong schema change is corrected by a new change.

So the previous release must run on the schema that a release leaves. A release can still name a version that no environment goes back past, for a reason other than the schema, see [the oldest release to go back to](docs/runbooks/release-flow.md#the-oldest-release-to-go-back-to).

- Safe in one release: a new table, and a new column that is nullable or has a default. The previous release ignores what it does not know.
- Split over releases: dropping or renaming a column or a table, narrowing a type, and adding NOT NULL or a constraint to a column that exists.

A rename of `status` to `state` takes three releases:

| Release | Schema | Application | Going back to the release before |
| --- | --- | --- | --- |
| N | adds `state` and copies the values | writes both and reads `state` | works, the release before uses `status` |
| N+1 | nothing | uses `state` only | works |
| N+2 | drops `status` | nothing | works back to N+1 only |

Drop the old column only when going back past that release is no longer needed. Say in the changelog line of that release how far back it can go.

Restoring a database to an earlier state is a matter of backup and recovery. The local stacks have neither.

### Migrations

A service changes its schema with numbered migration files that it runs when it starts. A service keeps them in `backend/services/<service>/migrations` as `<version>_<description>.sql`, and sqlx applies them under an advisory lock before the service opens its ports. The first migration of a service creates its whole schema. In seven services it is named `0001_schema_of_java_0_9_0.sql`, and it keeps that name because a released migration does not change. The crate `outlast` holds the SQL of its tables as `MIGRATIONS`, and the migration files of a service hold the same text, which tests compare.

The rules per stage:

- A feature branch may rewrite its own migrations until it is merged.
- On `main` a migration is corrected with a new migration. A later migration may drop what the same release added.
- A migration file that a release contains is fixed for good, and a new migration takes a higher number than every released one of its service or crate. The `migrations` step of `make verify` compares with the newest `vX.Y.Z` tag, fails in a shallow clone without tags, and before the first release checks only the names.
- A backport into a release branch holds no migration, and the step fails when it does. On a release branch and a backport the step compares with the newest release below their version, see [the runbook](docs/runbooks/release-flow.md#bring-a-fix-into-a-candidate).
- A migration of money-service that creates a table, or a column the service writes, grants `money_service` what the code needs of it in the same file, and the list in `backend/services/money-service/tests/privileges.rs` changes with it. No default privileges: a table without its grant stays closed to the service ([decision 0195](docs/decisions/archive/0.21.0/0195-the-grants-of-money-service-live-in-its-migrations-and-a-test-holds-their-list.md)).
- The section of the release in `CHANGELOG.md` names the schema changes and the oldest release it can go back to.

## Events

An event in `outlast_event` is never rewritten or deleted, so a service reads every format it ever wrote.

- A new fact is a new event name. A name that a release contains keeps its meaning for good.
- A field may be added to an event when the code reads the events without it. A field is never renamed, removed or given another meaning: write a new event name.
- An event holds what happened, in the words of the service, and no state after it. It holds no personal data, because it cannot be erased.
- The events of a service are in the row Kafka of its table in [docs/services.md](docs/services.md), and a PR that adds an event changes that row.

## Logging

Each backend log line takes the level of what it tells the operator:

| Level | Meaning | Example |
| --- | --- | --- |
| `ERROR` | An operator has to act: money may be wrong, or the system gave up | The rollback of a top-up failed, a bank account registration was lost, a merchant cannot be paid |
| `WARN` | Something outside the service failed, and the system recovers by itself through a retry, a deadline or the next run | banking-service did not answer the transfer |
| `INFO` | One line for each business state change, and for each expected refusal with its reason | Member 7 has no registered account, banking-service refused the transfer as invalid |
| `DEBUG` | Detail of one call, off by default | The command a handler received |

- An expected refusal, such as a member that is not valid, no registered account, a charge the bank refused or a transfer refused as invalid, is `INFO`, not `WARN`, so the count of `WARN` lines says that something is broken.
- A refusal is expected only when the caller who asked gets it as the answer. A refusal inside a scheduled run, such as a payout the bank refused or an admitted merchant whose account banking-service does not know, reaches nobody, so it is `ERROR`.
- Every line names the id of what it is about.
- A caught exception goes in as the last argument, so the line keeps its class and stack trace. Never log only its message.
- Never log a bank account number, or a whole request or command object.
- A failure is logged once, where it is caught. A web error handler that turns an exception into 4xx or 503 logs nothing more.

Every service logs at `INFO` by default. [docs/observability.md](docs/observability.md#log-levels) says how to raise the level of one service.

## Messages between releases

A release must work in any order of the services, because a service of the release before keeps running next to it during the rollout. Every service ignores a field it does not know in a Kafka record or in the body of an HTTP call, so a field may be added. A reader of the release before still has to do the right thing without it, and a new meaning that it must not miss, such as a new outcome, goes in a new event type, which the release before skips. Never remove a field that a reader of the release before needs, nor rename a message type.

## Changelog

On a PR into `main`, CI runs the `changelog` step with `CHANGELOG_BASE=origin/main`, which fails unless the branch adds a line to Unreleased in `CHANGELOG.md` or a commit message ends with the trailer `Changelog: none`.

`CHANGELOG.md` tells a reader what each release lets them do that the one before did not. Every PR into `main` that changes behaviour adds a line under `## [Unreleased]`, in the group that fits: `### Added`, `### Changed`, `### Fixed` or `### Security`, in that order. Write what changed for someone who uses or runs JayPay, not the PR title, and end the line with its PR or issue link, for example `([#12](https://github.com/chrysaor/jaypay-rs/pull/12))`.

A change that needs no entry, such as a typo, a CI internal or a test-only change, says so with the trailer `Changelog: none` at the end of one of its commit messages.

The `changelog` step of `make verify` checks the format. On a PR into `main`, CI also sets `CHANGELOG_BASE=origin/main`, and the step then fails unless the branch adds a line to Unreleased, adds a version section (the records of a release), or has a commit with that trailer. Run `CHANGELOG_BASE=origin/main make verify STEPS=changelog` to check a branch before you push it. Dependabot PRs and backports skip this check.

## Running locally

```
make images
make up
make smoke
make down
```

| Command | What it does |
| --- | --- |
| `make images` | Builds the services of the backend, the sites and the gateway |
| `make image SERVICE=<name>` | Builds the image of one service under the name `make images` gives it, and compiles only that service and what it uses. For several services `make images` is faster, because they share one build |
| `make up` | Writes `infra/docker/.env` with random secrets the first time, starts the Compose project `jaypay` and waits until every container is healthy. Every service proves its name with a token, as in a cluster, so a call from a container without one is refused: [service identity in Compose](docs/runbooks/compose-identity.md) says how to call a service directly. `make up STACK=top-up` starts only the workloads the top-ups of `make load` use, see [docs/load.md](docs/load.md) |
| `make seed` | Stops the stack, deletes its databases and the Kafka log, starts it again and fills it with the customers, the merchant, the bank accounts, the top-ups, the remittances and the payments of `scripts/stack/seed.json`, through the customer site. The operator account of `infra/docker/.env` makes the merchant corporate through the admin console. Everything else that the stack held is gone. It prints every address it seeds with its balance |
| `make smoke` | Drives the stack end to end through both sites: sign-up, bank account, top-ups through the saga, a payment, the staff roles, and the logs, traces and metrics. It prints the cause and exits non-zero on the first failure, and before it exits it writes the logs of every container of the Compose stack, with the values of `infra/docker/.env` redacted, to `build/stack-logs/smoke-<UTC time>`, or to `SMOKE_LOGS_DIR` when set, so they outlast `make down`. The smoke of a cluster, `make k8s-smoke`, writes none |
| `make down` | Stops the stack and keeps its volumes |

You need Docker and Python 3. Building and testing the backend needs rustup, which installs the toolchain that `backend/rust-toolchain.toml` pins. Node 24 or newer is needed only to build and test the frontend outside Docker. The admin console asks for a staff account. The first `make up` creates an admin, an operator and a viewer in the Keycloak realm `staff` from `STAFF_<ROLE>_USERNAME` and `STAFF_<ROLE>_PASSWORD` in `infra/docker/.env`. The customer site asks for a customer account. Sign in with an address that `make seed` prints and `SEED_CUSTOMER_PASSWORD` from `infra/docker/.env`, or sign up. [infra/docker/README.md](infra/docker/README.md) lists every other address, every key of that file, what the seed holds and what the smoke test checks step by step.

The first `make up` writes `infra/docker/.env` with random secrets. `make smoke` drives the running stack end to end, and `make e2e` drives the three sites of the running stack in a browser and deletes the accounts it signed up from the Keycloak realms `customer` and `partner` when it ends. CI runs the same targets in `smoke.yml` on every push to `main` and in `release.yml` on every push to a release branch, but not on pull requests, and uploads the service logs with the values of `.env` redacted when the smoke fails. After `make smoke` they run `make zap` and upload its reports as `zap-reports`.

`make scan` runs the Trivy filesystem scan and the gitleaks history scan from `SECURITY.md`.

## The gate

`make verify` runs the `CHANGELOG.md` format check, the check that no migration of the last release changed, the check of `docs/diagrams/`, `docs/services.md`, the README Service table and the volumes of `docs/cluster-state.md` against their sources, the check of `docs/events/` against the topics of the code, the English-only check, the check of `infra/docker/.env.example` and the site environment against `compose.yaml`, the unit tests of `scripts/` and the check of the exceptions in `image-exceptions.json`, the cases of the models in `docs/models/` checked with TLC, where a rule that was refused has to keep failing, see [decision 0172](docs/decisions/archive/0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md), terraform fmt, validate and test with the check that every variable and output of a module has a description and that the table in the `README.md` of each module matches the code, actionlint, the Helm lint and render of every workload with the Kubernetes schema check and the comparison with `compose.yaml`, cargo-deny on `backend/Cargo.lock` with the rules of `backend/deny.toml`, `npm audit` and the check of install scripts and licences on `frontend/package-lock.json`, the frontend lint, tests and build, and `cargo fmt --check`, `cargo clippy` with every warning an error and `cargo test` in `backend/`. `cargo test` is stopped and the step fails when it is still running after `VERIFY_TEST_DEADLINE` seconds, 2700 when unset and counted after the tests are built, so a test that hangs fails the gate. Before the tests, the step removes the containers of Testcontainers that a killed run left behind, unless `cargo test` or a binary that cargo built is still running on the host. It exits non-zero when any step fails and prints `FAILED: <steps>`, and it prints how long each step took. `make verify STEPS="docs backend"` runs a subset. Out of CI, the `backend` step tests only the crates that changed against `VERIFY_BACKEND_BASE`, `origin/main` when unset, in the branch, the working tree or untracked files, and the crates that depend on them, and the crates whose sources name a changed file or a folder above it, outside `backend/` such as `docs/events/schemas/envelope.json` or `infra/docker/settlement-clickhouse`, or in another crate through a relative path such as `../money-service/migrations`. `scripts/verify/affected_crates.py` finds them with `cargo metadata` and the sources. A crate that only reads a changed file is tested without the crates that depend on it, and a path that is only `../` segments is a base to join to and is not counted. A path a test builds from pieces is not found, so run `VERIFY_BACKEND=all` after changing a file a test reads that way. A changed file under `backend/` outside every crate, such as `Cargo.lock`, tests every crate, and a branch that changes no crate tests none. `VERIFY_BACKEND=all` tests every crate, and CI, where `CI` is set, always does. The backend tests of a service with a database start PostgreSQL through Testcontainers, so Docker must be running, and `make verify` and `make test` take the Docker socket from the current `docker context` when `DOCKER_HOST` is unset. CI calls the same target. On a push to `main`, `.github/workflows/smoke.yml` also runs `make images`, `make up`, `make smoke` and `make down`, and `release.yml` calls it on a push to `release/*` and publishes a release candidate only after it passes. It does not run on pull requests.

### Before a push and while CI runs

CI runs every step on every pull request, the backend tests in eight jobs. The job `changes` names the crates the pull request affects, and each of the eight tests its own among them and ends at once without any, see [decision 0294](docs/decisions/archive/0.23.0/0294-a-pull-request-tests-the-services-it-affects-and-main-tests-all.md). A change of `backend/Cargo.lock`, of a rule of the tests or of a path the rule cannot place runs all of them, as every push to `main` and to a release branch does. Each job restores the Cargo registry and the build of its part that the last run on `main` saved, see decision 0153. The tests of money-service run in four shares and those of payment-service in two, balanced by the measured time of each test binary, see [docs/testing.md](docs/testing.md#what-the-test-files-share) and decisions 0199 and 0240. `scripts/verify/ci_workflow.py` fails when the backend or the frontend job runs only for some changes, or when `main` would not test every crate. The self-test keeps its own filter. Before a push, run:

- the affected scope: `make verify STEPS=backend` and the steps that check what changed, such as `docs`, `frontend` or `charts`;
- a new test five times when it waits on a processor, Kafka, a scheduler or polling;
- `CHANGELOG_BASE=origin/main make verify STEPS=changelog`;
- `make verify-selftest` after adding a service under `backend/services`, or changing `scripts/` or a file that `scripts/verify/verify-selftest.sh` plants an error in. CI runs it in four jobs, each with a share of the cases, on every push to `main` and to a release branch, and on a pull request that changes a file outside `backend/` and `frontend/` other than `CHANGELOG.md`, or one of the files in them that `.github/workflows/ci.yml` lists under `selftest_inside`.

Then open the pull request as a draft, which CI checks and Codex does not review, and work on something else while CI runs. When a check fails, reproduce the step or the test that failed locally, fix it, run that part again, or everything when the fix is wide, and push. Once every check passes, mark the pull request ready. See [decision 0151](docs/decisions/archive/0.19.0/0151-ci-runs-the-whole-gate-on-every-pull-request-and-an-agent-runs-the-affected-scope.md).

The `docs` step fails on a conflict marker that a merge left in any file. It also checks `docs/architecture/`: the eight views and their index exist in English, in `ko/` and in `ja/`, a view has its five sections, a translation names the same states in its assessment and links to the same files as the English view, and every link leads to a file. It cannot tell whether a translation says the same as the original. A PR that changes what a view describes changes the view and both translations, see [decision 0134](docs/decisions/archive/0.19.0/0134-the-architecture-is-eight-views-of-five-sections-in-three-languages.md). The `english` step leaves out `docs/architecture/ko/` and nothing else.

## Service images

Every service runs the image this repository builds from `backend/services`. `infra/docker/service-images.yaml` lists the services, each as `image: jaypay/<service>` with `pull_policy: never`, and accepts nothing else, see decision 0019. Compose extends that file, the Collector template of the `dependency` chart reads it, and `scripts/verify/service_images.py` gives it to the Makefile and the checks.

The bar for a service is the smoke and end-to-end tests, `make smoke`, `make k8s-smoke` and `make e2e`, and the endpoints of `docs/api-contract.md`. The stack runs neither Axon Server nor DynamoDB Local and starts with empty data, see decision 0015.

## Release and hotfix, step by step

[docs/runbooks/release-flow.md](docs/runbooks/release-flow.md) has the steps of a release, of a fix for a candidate and of the correction of a published version. The owner confirms every tag and every release in the conversation.

## Reviews

A review of this repository, by a person or an AI, uses these levels and this form.

### Severity

| Level | Criterion |
| --- | --- |
| Critical | Loss of funds, double payment, serious loss of data, a fatal vulnerability |
| High | Broken data consistency, a major outage, a bypass of authorization |
| Medium | Lower performance, a limit on scaling, an operational risk |
| Low | A limited problem of code quality, maintainability, technical debt |
| Suggestion | An optional improvement, a direction for more study or review |

The severity is set by the likelihood, the reach of the impact, what an attacker needs first and the mitigations that exist, taken together.

### Template of one finding

```markdown
### [High] Title of the problem
- Location: repository / branch or commit / file:line
- Evidence: the code, configuration, log or test result
- Condition: a scenario that reproduces it
- Impact: funds, data, security, availability, performance, cost
- Fix: the recommended change, the alternatives and the tradeoffs
- Verification: a test that reproduces it, a regression test, fault injection
- Priority and prerequisites:
- Confidence / not confirmed:
```

A review is ordered as: summary, findings by severity, a plan by priority, what was not verified. It separates confirmed facts from inference and does not claim a test that was not run. It names a repository it cannot reach and a code location it did not confirm.

## What else to run after a change

Changed an HTTP endpoint, or a field of its request or response? Change `docs/api-contract.md` in the same PR. Changed a Kafka topic, who writes or reads it, or a field of a record? Change `docs/events/asyncapi.json` and its schema file by the rules of `docs/events.md`, and run `make events`. Changed the image of a dependency in `infra/docker/compose.yaml`? Run `make dependency-images`, which writes it into `deploy/envs/*/dependency`, and `make scan-third-party-images THIRD_PARTY_IMAGES=<image>`, which fails on a HIGH or CRITICAL finding with a fixed version that `image-exceptions.json` does not accept, see `SECURITY.md`. Changed a workload's environment or `mem_limit` in `infra/docker/compose.yaml`? Change `deploy/envs/local` the same way. Added a workload, changed a memory limit or changed an entry of `infra/docker/service-images.yaml`? Run `make k8s-up` and `make k8s-smoke` before the merge, because a container over its limit swaps on Compose and is killed on Kubernetes. Changed a port, a memory limit, a call between workloads, or a Kafka topic? Run `make diagrams` and update `docs/services.md`. Gave a dependency a volume, or took one away? Change its row in `docs/cluster-state.md`. Changed a variable or an output of a Terraform module? Give it a `description`, run `make terraform-docs` and commit the `README.md` of the module, see [infra/terraform/AGENTS.md](infra/terraform/AGENTS.md). Changed or removed words, a label or a role on a page? Search `frontend/e2e` for them, because the browser tests run only in Smoke, after the merge. Changed a page of the main flows? Run Smoke on the branch with `gh workflow run smoke.yml --ref <branch>` before the merge.

## Issues on the project board

Add it to the JayPay project and keep its Status current: Backlog without a milestone or while it waits for a decision, Ready, In Progress when work starts, Review when the PR is open, Verify while it is checked on a running stack, Done after the merge.

## Labels of a pull request

A pull request carries the milestone of its issue and two labels of it: the kind (`bug`, `enhancement`, `documentation`, `test`, `security`, `infra` or `architecture`) and `release: X.Y.Z`. `gh pr create --milestone X.Y.Z --label "release: X.Y.Z" --label <kind>` sets them.

`.github/workflows/pull-request-labels.yml` adds four more by the files a pull request changes, and removes one when no file names it any longer. `scripts/verify/pull_request_labels.py` holds the paths.

| Label | The pull request changes | What it tells |
| --- | --- | --- |
| `schema` | a migration of a service | The change is not reverted, and the previous release must run on it |
| `contract` | `docs/api-contract.md` or a file under `docs/events/` | A frontend, a merchant or a reader of an event is affected |
| `workload` | `infra/docker/compose.yaml`, a chart or a value of an environment | `make k8s-up` and `make k8s-smoke` may be due before the merge |
| `gate` | `scripts/verify/` or a workflow | The checks themselves changed |

The workflow checks out the base of the pull request, not its head, so it runs no code of the pull request, and its token may write pull requests and nothing else. A pull request from a fork gets no label. There is no label for a status, a size or a priority, and none for release notes, which come from `CHANGELOG.md`.

## Dependencies

After changing `backend/Cargo.toml`, a crate's `Cargo.toml` or any `package.json` under `frontend/`, run `make lock` and commit the changed `backend/Cargo.lock` and `package-lock.json`. `make verify STEPS=dependencies` fails on a crate with an advisory, a yanked or unmaintained crate, a licence that `backend/deny.toml` does not allow, and a source other than crates.io. Fix the dependency. An `ignore` in `backend/deny.toml` needs a reason and an issue. `make verify STEPS=npm` fails on an npm package with an advisory, with an install script that `frontend/npm-packages.json` does not list with a reason, or with a licence that file does not allow. `frontend/.npmrc` keeps npm from running install scripts and from resolving a release younger than 5 days.

## Decision records

A record of a decision is added in the PR that makes it. A decision picks one of the options an issue names, adds or removes a component, or changes a rule. Record only reasons that the issue, the PR or the owner gave. Its Release section names the release it goes into, `X.Y.Z (unreleased)` while it is only on `main`.
