# 0042. The environment repository holds a copy of the Terraform modules

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

Since decision [0027](0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md) a root module of the environment repository names each module of this repository by a Git address and a full commit. Before the first run on AWS the owner read what `dev` would create and had to go between the two repositories: the root module and its values in one, the resources in the other. The owner said on 2026-12-05 that what an environment was deployed from should read in one source repository.

## Options

- Keep the address and the commit.
- A repository that holds only the modules, private.
- Move the modules into the environment repository, with their tests.
- Keep the modules and their tests here, and copy them into the environment repository when it takes a new version.

## Decision

The owner picked the last option on 2026-12-05.

- This repository keeps `infra/terraform/modules`, their tests and the `terraform` step of `make verify`. It stays public and names no account.
- The environment repository holds everything Terraform in `terraform/`, with a copy of the modules in `terraform/modules/`. `terraform/modules/SOURCE` names this repository and the full commit the copy came from, and the root modules read `../modules/<name>`.
- `./terraform/modules.sh take <commit>` in the environment repository brings the modules of a commit, through a pull request that shows the changed lines.
- A change made in the copy is allowed, because there is one environment repository. The owner settles it when a new version comes in: `./terraform/modules.sh status` shows what the copy holds that its commit does not, and `take` shows the same and stops before it replaces the copy, unless it is told to discard the change.

This replaces one line of 0027, that a root module names a module by the full commit of a release. The rest of 0027 stands.

## What we gave up

- The same files are in two repositories.
- A change made only in the copy reaches AWS without the tests of the module, and the two differ until someone puts it into this repository.
- Two environments cannot run two versions of a module from one copy.

## When to decide again

- When a second environment repository, or a second environment that must run another version of a module, exists.
- When the modules get users outside JayPay. A repository of their own with version tags fits that.

## Links

- Issue [#193](https://github.com/chrysaor/jaypay-rs/issues/193)
- Decision [0027](0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md)
