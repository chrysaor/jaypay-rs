# 0038. GitHub Actions applies Terraform with short-lived credentials, after an approval

## Release

0.13.0 (unreleased)

## Status

accepted

## Context

The environment repository was set up for a person who runs `terraform apply` with an AWS profile. The owner asked on 2026-12-04 to apply Terraform from GitHub Actions the way the common practice has it.

## Options

- A person applies from a laptop with a profile.
- GitHub Actions applies with an access key stored as a secret.
- GitHub Actions applies with credentials from OpenID Connect, plans in the pull request, and applies a saved plan after a merge and an approval.

## Decision

The third option, [#173](https://github.com/chrysaor/jaypay-rs/issues/173).

- No key is stored. A role names the exact subjects of the jobs that may assume it, as the guide of GitHub requires at least one condition on the subject.
- Two roles for an environment. Pull requests and the main branch plan with one that cannot change anything. Only a job of the GitHub environment assumes the one that applies, and the environment takes jobs only from the main branch.
- A merge plans and saves the plan. A person reads it and starts the run that applies the saved plan of that run. Terraform treats a saved plan as approved, asks no question, and refuses it when the state changed after it was made.
- The run by hand is the approval. GitHub refused required reviewers for the environment of the environment repository, which is private: "Please ensure the billing plan supports the required reviewers protection rule".
- The root module that creates the state bucket and these roles is still applied by a person, because the roles do not exist before it.

## What we gave up

- The role that applies has broad rights, because the environment creates roles, a network, a cluster and a database. Its trust is the narrow part.
- A plan in a pull request reads the state, which holds whatever the resources keep in it.
- A rule of GitHub that holds the job until a reviewer approves. Whoever can run a workflow on the main branch can apply.

## When to decide again

- When someone other than the owner opens pull requests in the environment repository.
- When the rights of the role that applies can be listed from what the environments create.
- When the account has a plan with required reviewers for a private repository.

## Links

- Issue [#173](https://github.com/chrysaor/jaypay-rs/issues/173)
- Decisions [0027](0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md)
- [Configuring OpenID Connect in Amazon Web Services](https://docs.github.com/en/actions/how-tos/secure-your-work/security-harden-deployments/oidc-in-aws)
- [Running Terraform in automation](https://developer.hashicorp.com/terraform/tutorials/automation/automate-terraform)
