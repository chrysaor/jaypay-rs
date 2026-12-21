# 0042. A Terraform repository holds the environments and a copy of the modules

## Release

0.14.0

## Status

superseded by [0047](0047-the-terraform-repository-reads-the-modules-by-version.md) for the copy of the modules. The Terraform repository of its own and the rest stand

## Context

Since decision [0027](../0.12.0/0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md) a root module of the environment repository names each module of this repository by a Git address and a full commit. Before the first run on AWS the owner read what `dev` would create and had to go between the two repositories: the root module and its values in one, the resources in the other. The owner said on 2026-12-05 that what an environment was deployed from should read in one source repository. The environment repository also held two kinds of work, the AWS resources and what Argo CD deploys into a cluster, and the owner asked on the same day for three repositories: the application, the environment values with Argo CD, and Terraform.

## Options

- Keep the address and the commit.
- A repository that holds only the modules, private.
- Move the modules into the environment repository, with their tests.
- Keep the modules and their tests here, and copy them next to the root modules when an environment takes a new version. The root modules and the copy stay in the environment repository, in a directory of their own.
- The same copy, with the root modules in a repository that holds only Terraform.

## Decision

The owner picked the last option on 2026-12-05.

- This repository keeps `infra/terraform/modules`, their tests and the `terraform` step of `make verify`. It stays public and names no account.
- The Terraform repository, chrysaor/jaypay-rs-infra, private, holds the root module of each environment, the workflows that plan and apply them, and a copy of the modules in `modules/`. The environment repository keeps what Argo CD deploys and no Terraform. `modules/SOURCE` names this repository and the full commit the copy came from, and the root modules read `../modules/<name>`.
- `./modules.sh take <commit>` in the Terraform repository brings the modules of a commit, through a pull request that shows the changed lines.
- A change made in the copy is allowed, because one repository uses the modules. The owner settles it when a new version comes in: `./modules.sh status` shows what the copy holds that its commit does not, and `take` shows the same and stops before it replaces the copy, unless it is told to discard the change.

This replaces two lines of 0027: that a root module names a module by the full commit of a release, and that the root modules live in the environment repository. The state in S3 and the rest of 0027 stand.

## What we gave up

- The same files are in two repositories.
- A change made only in the copy reaches AWS without the tests of the module, and the two differ until someone puts it into this repository.
- Two environments cannot run two versions of a module from one copy.
- A third repository to keep, with its own branch protection, variables and trust of the roles.

## When to decide again

- When a second repository that uses the modules, or a second environment that must run another version of a module, exists.
- When the modules get users outside JayPay. A repository of their own with version tags fits that.

## Links

- Issue [#193](https://github.com/chrysaor/jaypay-rs/issues/193)
- Decision [0027](../0.12.0/0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md)
