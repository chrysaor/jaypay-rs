# Contributing

Everything runs from the repository root through `make`. You need Docker, rustup, Node 24 and Python 3. rustup installs the toolchain that `backend/rust-toolchain.toml` pins the first time cargo runs in `backend/`. Run `make` to list the targets.

## How it is built

One maintainer develops JayPay with coding agents. The agents follow the rules in [CLAUDE.md](CLAUDE.md), and the maintainer decides what to build, answers the open decisions and confirms every release.

- Every change starts from an issue. An agent branches from `develop`, writes the failing test first, and opens a pull request that names the issue.
- `make verify` is the one gate. Agents run it before they report work as done, and CI runs the same target on every pull request.
- On every push to `develop` and to a release branch, CI also starts the Compose stack and runs `make smoke`, and `release.yml` publishes images only after that smoke passed.
- An agent merges its pull request into `develop` once CI passes. Merging into `master` and tagging a release need the maintainer's confirmation every time.
- A pull request that makes a decision adds a record to `docs/decisions/`, and a bug that reached `develop` or took more than one attempt gets a retrospective in `docs/retrospectives/`. The records of the Java version are in its [decisions](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md) and [retrospectives](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/retrospectives/README.md).

## Commands and layout

Every command runs from the repository root. Run `make` to list all of them.

| Command | What it does |
| --- | --- |
| `make build`, `make test` | Builds and tests the Cargo workspace in `backend/` and the frontend |
| `make verify` | Runs the gate that CI runs: `changelog migrations docs english env scripts terraform actionlint charts dependencies frontend backend`. `make verify STEPS="docs backend"` runs only the named steps |
| `make verify-selftest` | Plants errors and proves that the gate fails on each of them |
| `make e2e` | Gives the demo shop an API key, then drives the sites of the running stack in a browser, with a payment on the shop |
| `make coverage` | Prints the line coverage of the frontend tests |
| `make scan`, `make scan-images`, `make scan-third-party-images` | Runs the Trivy and gitleaks scans, the Trivy image scan of the images this repository builds, or of the third-party images the stacks run, see [SECURITY.md](SECURITY.md#image-findings) |
| `make lock` | Refreshes `backend/Cargo.lock` and `frontend/package-lock.json` after a version change |
| `make diagrams` | Regenerates `docs/diagrams/*.svg` after a change to the calls, `compose.yaml` or `service-images.yaml` |
| `make release-branch VERSION=X.Y.Z` | Cuts `release/X.Y.Z` from `origin/develop` |

Docker must be running for `make verify`. The terraform, actionlint, Helm, kubeconform, Trivy and gitleaks checks run from images pinned by digest, and cargo-deny from a release archive pinned by SHA-256 in a pinned Rust image, so you install none of them.

| Path | What it holds |
| --- | --- |
| `backend/` | Cargo workspace: the Rust services and the crates they share, on the toolchain of `rust-toolchain.toml`. It holds the eight services in `services/` and the crate every service shares, `libs/common`. The services take the outbox, the inbox, the deadlines, the sagas and the event store on PostgreSQL from the crate [durably](https://github.com/chrysaor/durably) on crates.io, at the version `backend/Cargo.toml` names |
| `frontend/` | npm workspace with the three sites and their shared packages, see [frontend/README.md](frontend/README.md) |
| `infra/docker/` | `compose.yaml`, `service-images.yaml` and the configuration of every container, see [infra/docker/README.md](infra/docker/README.md) |
| `infra/terraform/` | The Terraform modules and examples, see [infra/terraform/README.md](infra/terraform/README.md) |
| `deploy/` | Helm charts and the values of every workload per environment, see [deploy/README.md](deploy/README.md) |
| `scripts/verify/` | `verify.sh`, its self-test and the checks that `make verify` runs |
| `scripts/stack/` | What starts, seeds, checks, drives and reads the Compose stack |
| `scripts/cluster/` | What starts and checks a cluster |
| `scripts/release/` | Release candidates, promotion, the charts and the merge of a Dependabot PR |
| `docs/` | The documents that the [README](README.md#documents) lists |

`master` holds released code and `develop` is the integration branch. A change goes from `feature/<issue>-<name>` through a pull request into `develop`, a release from `release/X.Y.Z` through a pull request into `master` and the tag `vX.Y.Z`, which publishes the images this repository builds to `ghcr.io/chrysaor/jaypay-rs-<name>` and creates the GitHub Release. [CONTRIBUTING.md](CONTRIBUTING.md) has the branch table, the steps for a change, the release steps and the hotfix flow.

## Branches

| Branch | Role |
| --- | --- |
| `master` | Released code. Each release is a `vX.Y.Z` tag on a merge commit. |
| `develop` | Integration branch. Feature PRs target it. |
| `feature/<issue>-<short-name>` | One issue. Branches from `develop`, merges into `develop`. |
| `release/X.Y.Z` | Release candidate. Branches from `develop`, merges into `master`, then back into `develop`. |
| `hotfix/<issue>-<short-name>` | Urgent fix. Branches from `master` and merges into a `release/X.Y.Z` cut from `master`, which then goes the way of a release, because only a release branch builds the candidate a tag publishes. |

Nobody pushes to `master` or `develop` directly; every change goes through a PR. `master` requires a PR but no approval, because the repository owner opens the PRs and cannot approve their own.

Who merges:

- Into `develop`: an agent merges once CI passes.
- Dependabot PRs into `develop`: patch and minor updates merge by themselves once the required checks pass. Major updates wait for a person.
- Into `master`, and every `vX.Y.Z` tag: an agent acts only after the owner confirms explicitly in the conversation. Without that, nobody merges into `master` or tags.

## Making a change

1. Open an issue, or pick one. A new issue gets at least one label (`bug`, `enhancement`, `documentation`, `test`, `security`, `infra`, `architecture` or `needs-decision`) and the milestone of the release it targets.
2. `git switch -c feature/<issue>-<short-name> origin/develop`
3. Write a failing test, then make it pass.
4. Add a line to Unreleased in `CHANGELOG.md`, see [Changelog](#changelog). A PR that makes a decision also adds a record to `docs/decisions/` that names the release it goes into, in the format of [the Java version's records](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md).
5. `make verify`. It runs every check CI runs and prints `FAILED: <steps>` when something breaks. Its `charts` step renders every workload in `deploy/envs` and fails when `deploy/envs/local` and `infra/docker/compose.yaml` disagree, so a change to a workload's environment or `mem_limit` in one needs the same change in the other.
6. Open a PR against `develop` with the template filled in and `Closes #<issue>`.
7. Merge after CI passes.
8. Close the issue. `Closes` only fires on `master`, so merging into `develop` leaves it open.

## Schema changes

The application goes back, the database only goes forward. A change that reached a database is never reverted: dropped data does not return, and data written since would be lost. When a release fails, the previous application version runs again on the schema as it is. A wrong schema change is corrected by a new change.

So the previous release must run on the schema that a release leaves.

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

A service changes its schema with numbered migration files that it runs when it starts. A Rust service keeps them in `backend/services/<service>/migrations` as `<version>_<description>.sql`, and sqlx applies them under an advisory lock before the service opens its ports. A Rust service that takes over the database of a Java service makes the schema of the Java version 0.9.0 its first migration, with `if not exists`, so it changes nothing in a database the Java version left. A Rust service that starts with empty data creates its whole schema in its first migration. A durably crate keeps its SQL in `backend/libs/<crate>/migrations` under the same names, exposes it as `MIGRATIONS`, and follows the same rules.

The rules per stage:

- A feature branch may rewrite its own migrations until it is merged.
- On `develop` a migration is corrected with a new migration. A later migration may drop what the same release added.
- A migration file that a release contains is fixed for good, and a new migration takes a higher number than every released one of its service or crate. The `migrations` step of `make verify` compares with the newest `vX.Y.Z` tag, fails in a shallow clone without tags, and before the first release checks only the names.
- A release branch only adds the migrations that a fix needs.
- The release PR lists the schema changes and the oldest release it can go back to.

## Events

An event in `durably_event` is never rewritten or deleted, so a service reads every format it ever wrote.

- A new fact is a new event name. A name that a release contains keeps its meaning for good.
- A field may be added to an event when the code reads the events without it. A field is never renamed, removed or given another meaning: write a new event name.
- An event holds what happened, in the words of the service, and no state after it. It holds no personal data, because it cannot be erased.
- The table of the events of a service is in [docs/services.md](docs/services.md), and a PR that adds an event adds a row.

## Logging

Each backend log line takes the level of what it tells the operator:

| Level | Meaning | Example |
| --- | --- | --- |
| `ERROR` | An operator has to act: money may be wrong, or the system gave up | The rollback of a top-up failed, a bank account registration was lost, a merchant cannot be paid |
| `WARN` | Something outside the service failed, and the system recovers by itself through a retry, a deadline or the next run | banking-service did not answer the transfer |
| `INFO` | One line for each business state change, and for each expected refusal with its reason | Member 7 has no registered account, banking-service refused the transfer as invalid |
| `DEBUG` | Detail of one call, off by default | The command a handler received |

- An expected refusal, such as a member that is not valid, no registered account, a charge the bank refused or a transfer refused as invalid, is `INFO`, not `WARN`, so the count of `WARN` lines says that something is broken.
- A refusal is expected only when the caller who asked gets it as the answer. A refusal inside a scheduled run, such as a payout the bank refused or a merchant without a bank account, reaches nobody, so it is `ERROR`.
- Every line names the id of what it is about.
- A caught exception goes in as the last argument, so the line keeps its class and stack trace. Never log only its message.
- Never log a bank account number, or a whole request or command object.
- A failure is logged once, where it is caught. A web error handler that turns an exception into 4xx or 503 logs nothing more.

Every service logs at `INFO` by default. [docs/services.md](docs/services.md#log-levels) says how to raise the level of one service.

## Messages between releases

A release must work in any order of the services, because a service of the release before keeps running next to it during the rollout. Every service ignores a field it does not know in a Kafka record or in the body of an HTTP call, so a field may be added. A reader of the release before still has to do the right thing without it, and a new meaning that it must not miss, such as a new outcome, goes in a new event type, which the release before skips. Never remove a field that a reader of the release before needs, nor rename a message type.

## Changelog

`CHANGELOG.md` tells a reader what each release lets them do that the one before did not. Every PR into `develop` that changes behaviour adds a line under `## [Unreleased]`, in the group that fits: `### Added`, `### Changed`, `### Fixed` or `### Security`, in that order. Write what changed for someone who uses or runs JayPay, not the PR title, and end the line with its PR or issue link, for example `([#12](https://github.com/chrysaor/jaypay-rs/pull/12))`.

A change that needs no entry, such as a typo, a CI internal or a test-only change, says so with the trailer `Changelog: none` at the end of one of its commit messages.

The `changelog` step of `make verify` checks the format. On a PR into `develop`, CI also sets `CHANGELOG_BASE=origin/develop`, and the step then fails unless the branch adds a line to Unreleased, adds a version section (a release merged back), or has a commit with that trailer. Run `CHANGELOG_BASE=origin/develop make verify STEPS=changelog` to check a branch before you push it. Dependabot PRs and PRs into `master` skip this check.

## Releasing

1. `make release-branch VERSION=X.Y.Z`, then `git push -u origin release/X.Y.Z`. It stops before it does anything when the working tree or the index holds uncommitted changes, which would end up in the release commit, and it fails when Unreleased is empty. Otherwise the branch starts with one commit, `chore: release X.Y.Z`, that turns Unreleased into `## [X.Y.Z] - <today>` with an empty Unreleased above it.
2. On the release branch, drop `(unreleased)` from the decision records of the release and from the index in `docs/decisions/README.md`. `make release-branch` does not change these files. Commit and push.
3. Each push to the release branch runs `release.yml`. It runs the smoke of `smoke.yml` against the Compose stack, verifies, builds every image of this repository for `linux/amd64` and `linux/arm64` on a runner of each architecture, fails on HIGH or CRITICAL findings in either, and only once the smoke passed publishes `ghcr.io/chrysaor/jaypay-rs-<name>:X.Y.Z-rc.<sha>` as an image list of the two. The images of one architecture stay in the registry as `X.Y.Z-rc.<sha>-amd64` and `X.Y.Z-rc.<sha>-arm64`. Deploy the candidate and check it.
4. Open a PR from `release/X.Y.Z` into `master`, and merge it once the owner confirms.
5. After the merge, and with the owner's confirmation, tag the merge commit and push the tag:
   `git tag vX.Y.Z <merge-commit> && git push origin vX.Y.Z`
   `release.yml` builds nothing. `scripts/release/release_candidate.py` takes the second parent of the merge commit, the head of the release branch, and fails when the merge commit holds anything else, such as a change on `master` that the release branch lacks. `make promote` then gives `ghcr.io/chrysaor/jaypay-rs-<name>:vX.Y.Z` to the digest of `X.Y.Z-rc.<sha>` of that commit, the candidate that passed the smoke, `make verify` and the scan, and fails before it tags any image when one candidate is missing. It creates the GitHub Release with the `## [X.Y.Z]` section of `CHANGELOG.md` as its notes. On both the release branch and the tag, the release workflow reads that section first and fails before it builds or tags anything when it is missing. Creating the Release is retried, and a rerun passes when the Release exists.
6. Merge `release/X.Y.Z` back into `develop`.

## Running locally

```
make images
make up
make smoke
make down
```

| Command | What it does |
| --- | --- |
| `make images` | Builds the eight services, the three sites and the gateway |
| `make up` | Writes `infra/docker/.env` with random secrets the first time, starts the Compose project `jaypay` and waits until every container is healthy |
| `make seed` | Stops the stack, deletes its databases and the Kafka log, starts it again and fills it with the customers, the merchant, the bank accounts, the top-ups, the remittances and the payments of `scripts/stack/seed.json`, through the customer site. The operator account of `infra/docker/.env` makes the merchant corporate through the admin console. Everything else that the stack held is gone. It prints every address it seeds with its balance |
| `make smoke` | Drives the stack end to end through both sites: sign-up, bank account, top-ups through the saga, a payment, the staff roles, and the logs, traces and metrics. It prints the cause and exits non-zero on the first failure |
| `make down` | Stops the stack and keeps its volumes |

You need Docker and Python 3. Building and testing the backend needs rustup, which installs the toolchain that `backend/rust-toolchain.toml` pins. Node 24 or newer is needed only to build and test the frontend outside Docker. The admin console asks for a staff account. The first `make up` creates an admin, an operator and a viewer in the Keycloak realm `staff` from `STAFF_<ROLE>_USERNAME` and `STAFF_<ROLE>_PASSWORD` in `infra/docker/.env`. The customer site asks for a customer account. Sign in with an address that `make seed` prints and `SEED_CUSTOMER_PASSWORD` from `infra/docker/.env`, or sign up. [infra/docker/README.md](infra/docker/README.md) lists every other address, every key of that file, what the seed holds and what the smoke test checks step by step.

The first `make up` writes `infra/docker/.env` with random secrets. `make smoke` drives the running stack end to end, and `make e2e` drives the three sites of the running stack in a browser and deletes the accounts it signed up from the Keycloak realms `customer` and `partner` when it ends. CI runs the same targets in `smoke.yml` on every push to `develop` and in `release.yml` on every push to a release branch, but not on pull requests, and uploads the service logs with the values of `.env` redacted when the smoke fails.

`make scan` runs the Trivy filesystem scan and the gitleaks history scan from `SECURITY.md`.
