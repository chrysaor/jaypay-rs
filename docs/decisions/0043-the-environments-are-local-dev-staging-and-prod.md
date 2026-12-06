# 0043. The environments are local, dev, staging and prod

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

One environment had two names. Terraform called the environment on AWS `dev`, with the cluster `jaypay-dev`, and the environment repository, the namespace and the secret called it `staging`. `deploy/envs` held `development` for the local kind cluster, `staging` and `production`, and `development` read like `dev`.

## Options

- Keep `development`, `staging` and `production`, with the environment on AWS as `staging`.
- `local`, `dev`, `staging` and `prod`, with the environment on AWS as `dev`.

## Decision

The owner decided on 2026-12-06, and gave these reasons: local, dev, staging and prod are the basic set, the environment on AWS now is the dev server, for now dev and staging are one in concept, and prod is empty.

- `local` is the kind cluster of `make k8s-up`, `development` before.
- `dev` is the environment on AWS, `staging` before. A release candidate goes to it first, with `make deploy-dev`.
- `staging` is empty. This repository holds no example values of it. `make cluster-up` hands it over once the environment repository holds values of it.
- `prod` is empty, `production` before. `make promote-prod` copies the charts and the digests of `dev` to it.
- Each environment deploys to the namespace of its name, and the names that the scripts, the checks and the docs use follow.
- `make cluster-up` skips an environment whose directory in the environment repository is missing or holds no values file of a workload, so the empty `staging/` and `prod/` there stop nothing.

## What we gave up

- A namespace cannot be renamed. A cluster that runs the old names is taken down and started again, and its volumes do not move.
- The environment repository moves its directories and the addresses in its values in the same step, and the secret of the environment on AWS gets a new name.
- Records, retrospectives and released changelog sections keep the old names.

## When to decide again

- When `staging` gets a cluster or values of its own. The promotion then needs a step from `dev` to `staging` and from `staging` to `prod`.
- When each environment runs in a cluster of its own, which asks where `platform` lives. Issue [#199](https://github.com/chrysaor/jaypay-rs/issues/199) leaves that open.

## Links

- Issue [#199](https://github.com/chrysaor/jaypay-rs/issues/199)
