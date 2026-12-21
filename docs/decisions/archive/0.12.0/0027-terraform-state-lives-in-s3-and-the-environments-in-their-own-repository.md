# 0027. Terraform state lives in S3, and the environments in their own repository

## Release

0.12.0

## Status

accepted. How a root module names a module and which repository holds the root modules are replaced by [0042](../0.14.0/0042-a-terraform-repository-holds-the-environments-and-a-copy-of-the-modules.md)

## Context

`infra/terraform/envs/dev` had no backend, so its state was a local file, and the README described an S3 backend as something to add by hand. The owner asked on 2026-12-02 to keep the state in S3, the usual practice, and proposed the environment repository as its place. A backend names a bucket, a region and an account, which this public repository must not hold. [#82](https://github.com/chrysaor/jaypay-rs/issues/82) lists what to decide.

## Options

Where the root module of an environment and its backend live:

- The private environment repository.
- This repository, with the backend values in a file that is not committed.
- A local state file, as before.

Which environment repository:

- A new private repository for the Rust version.
- `jaypay-env`, which holds the values of the Java version.

The state of the module that creates the bucket:

- Moved into the bucket after the first apply.
- A local file.

The lock:

- `use_lockfile` alone.
- A DynamoDB table as well, for a Terraform older than 1.10.

How a module change reaches an environment:

- The full commit of a release.
- The release tag.
- A tag of its own for each module change.

## Decision

The owner confirmed S3 on 2026-12-03 and took the recommendation of the report for the rest.

- This repository holds `infra/terraform/modules` and `infra/terraform/examples`, without account data. `make verify STEPS=terraform` checks every module and every example without credentials.
- The root module of each environment, its backend and its values live in a new private repository for the Rust version. `jaypay-env` stays as the record of the Java version.
- `modules/state-bucket` creates the bucket: versioning, encryption with a KMS key of its own, public access blocked, a policy that denies requests without TLS, and one IAM policy for each environment that reaches only the state and the lock of that environment.
- One state for each environment, under `jaypay/<environment>/terraform.tfstate`.
- The root module that creates the bucket moves its own state into the bucket after the first apply, under `jaypay/bootstrap/terraform.tfstate`.
- The lock is `use_lockfile`. There is no DynamoDB table, because `required_version` already demands Terraform 1.10.
- A root module names a module of this repository by the full commit of a release, the rule the environment repository of the Java version used for its charts, because a tag can move.

## What we gave up

- A module change reaches an environment over two repositories, and between releases only by naming a commit that is not a release.
- The environment repository needs its own check of `fmt` and `validate`.
- The policy of the bootstrap state is not created by the module. Whoever applies `bootstrap/` needs wider rights on the bucket.
- The bucket has no access log, which would take a second bucket. `.trivyignore.yaml` names the rule.
- The KMS key costs a monthly fee, where AES256 with the key of S3 costs nothing. The Trivy scan of the PR failed on AES256, rule AWS-0132.
- `infra/terraform/envs/dev` is gone from this repository. `examples/environment` holds what it held.

## When to decide again

When CI or a GitOps controller applies an environment, or when a second person applies one.

## Links

- Issue [#82](https://github.com/chrysaor/jaypay-rs/issues/82)
