# 0047. The Terraform repository reads the modules by version, not from a copy

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

Decision [0042](0042-a-terraform-repository-holds-the-environments-and-a-copy-of-the-modules.md) put a copy of `infra/terraform/modules` into the Terraform repository, chrysaor/jaypay-rs-infra, so that what an environment is made from reads in one repository. On 2026-12-06 the owner asked to run that repository the way the industry does. The report of that day named the copy as the point where it differs: the same files in two repositories, a change that can stay only in the copy, and one version for every environment. The owner answered that naming the modules by a tag is fine.

The first attempt showed a limit. The tag `v0.13.0` holds the fixes of [#217](https://github.com/chrysaor/jaypay-rs/issues/217) and not the modules `secrets` and `sites`, which are on `develop` for 0.14.0. No tag holds all seven modules before 0.14.0.

## Options

- Keep the copy of 0042.
- Name each module by a Git address and a version tag of this repository.
- A repository of the modules alone, with its own tags.

## Decision

The owner picked the second option on 2026-12-06.

- A root module of the Terraform repository names a module as `git::https://github.com/chrysaor/jaypay-rs.git//infra/terraform/modules/<name>?ref=<ref>`. The repository holds no `modules/` and no `modules.sh`.
- `<ref>` is the tag of a release, `vX.Y.Z`. Until 0.14.0 it is one full commit of `develop` for all modules, because no tag holds them all.
- A new version comes in through a pull request that changes the ref, and the plan of each environment on that pull request shows what it changes in AWS. Dependabot proposes a new tag.
- A module changes only here, where its tests and `make verify` run.
- The Terraform repository runs tflint and the Trivy configuration scan on its root modules and on the modules they name, without credentials, and keeps its own `.trivyignore.yaml`.
- The secrets of the module `secrets` are encrypted with a KMS key of the module. The scan there found the default key, which the scan here did not see, because the example stores no secret that Trivy evaluates.

This replaces the copy of 0042. The repository of its own for Terraform, private, and the rest of 0042 stand.

## What we gave up

- What an environment is made from no longer reads in one repository. The root module is there and the resources are here, at the ref.
- A plan needs this repository to be reachable. It is public, so no credential is involved.
- A fix of a module reaches an environment only after a commit here, and after 0.14.0 only after a release or a ref that names a commit.
- Dependabot follows tags. A ref that names a commit gets no proposal.

## When to decide again

- When the modules get users outside JayPay, or when a module has to change faster than the application is released. A repository of the modules with its own tags fits that.

## Links

- Issue [#223](https://github.com/chrysaor/jaypay-rs/issues/223)
- Decision [0042](0042-a-terraform-repository-holds-the-environments-and-a-copy-of-the-modules.md)
