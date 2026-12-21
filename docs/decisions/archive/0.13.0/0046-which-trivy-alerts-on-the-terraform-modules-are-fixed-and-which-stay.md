# 0046. Which Trivy alerts on the Terraform modules are fixed and which stay

## Release

0.13.0

## Status

accepted

## Context

The release pull request of 0.13.0 showed a failed `Trivy` check: ten alerts of code scanning on `infra/terraform/modules`, two critical, one high, five medium and two low. The `trivy` job passed, because it only uploads its findings. The owner chose on 2026-12-06 to settle the alerts before the release.

The alerts come from `examples/environment`, which calls the modules as the environment of a trial does: created for a test and destroyed after it.

## Options

- Fix every alert in the modules.
- Dismiss every alert.
- Fix what costs little and holds for every environment, and name the rest in `.trivyignore.yaml` with its reason.

## Decision

The third. The owner chose to settle the alerts before the release. Which alert is fixed and which stays was chosen in the pull request of issue #217, and the owner may overrule each one.

Fixed:

- AWS-0038. The cluster writes all five logs of its control plane, `controllerManager` and `scheduler` too.
- AWS-0077. The database keeps the backups of 7 days unless `backup_days` says otherwise, 1 before.
- AWS-0079. The storage of the database is encrypted with a KMS key of the module, as the state bucket is since decision 0027.
- AWS-0178. The network writes a flow log of all traffic to a log group of the module, kept for 7 days. The owner asked for it on 2026-12-06.
- AWS-0017. The log group of the control plane and the one of the flow log are each encrypted with a KMS key of their module, which only CloudWatch Logs may use, and only for that log group. The owner asked for it on 2026-12-06.
- AWS-0133. The instance of the database keeps Performance Insights for 7 days, the period without a fee, under the key of the storage. The owner asked for it on 2026-12-06. AWS recommends a minimum of 2 ACU with it and names it no reason that keeps an instance from pausing. While the instance is paused it collects nothing.

Stay, each with a statement in `.trivyignore.yaml`:

- AWS-0040, AWS-0041. The API of the cluster answers from outside, only to the address blocks in `api_access`, and the module refuses `0.0.0.0/0`. A person and the apply of GitHub Actions reach it without a path into the network.
- AWS-0343. `kept_after_destroy` is true by default and protects the database. The example sets it to false, because the owner destroys the environment after each test, without a snapshot.

## What we gave up

- The statements hold for the module, so for every environment that uses it. An environment that is kept gets the same public API, and no alert says so.
- Three keys, of the database and of the two log groups, cost a monthly fee each while the environment exists, and the flow log costs by its amount.
- The keys, the flow log, Performance Insights and the two new logs were checked with `terraform test`, which plans. No apply ran them. A key policy that CloudWatch Logs refuses fails the first apply.

## When to decide again

- Before an environment that is kept, such as `prod`: the public API.
- When the database with a minimum of 0 ACU runs short of memory with Performance Insights on.
- When a rule of Trivy changes and an alert here no longer fits its statement.

## Links

- Issue [#217](https://github.com/chrysaor/jaypay-rs/issues/217)
- Decision [0027](../0.12.0/0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md)
