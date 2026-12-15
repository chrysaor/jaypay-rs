# 0165. The environment repository refuses a pod that breaks a pod rule, and this repository warns

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

Decision [0097](archive/0051-0100/0097-the-api-server-checks-every-pod-of-an-environment-against-three-rules.md) bound three pod rules, `pinned-image`, `non-root` and `memory-limit`, to every environment with `validationActions: [Warn, Audit]`, and left the refusal to a second step. [#386](https://github.com/chrysaor/jaypay-rs/issues/386) is that step. The values of `local`, `dev`, `prod` and `platform` in this repository run `working-tree` images without a digest on the local cluster, so they cannot pass the rule of a pinned image.

## Options

0097 named two ways for the local cluster:

1. Every environment refuses, and the values of this repository name `localhost/jaypay-rs-` in `unpinnedImages`, which lets any image of that name through.
2. The values of this repository keep the warning, and the values that the environment repository holds for AWS refuse.

The owner chose 2 on 2026-12-08.

## Decision

- `deploy/envs/<env>/admission-policy.yaml` of this repository keeps `validationActions: [Warn, Audit]` in `local`, `dev`, `prod` and `platform`.
- `make deploy-dev` sets `validationActions: [Deny, Audit]` in `dev/admission-policy.yaml` of the environment repository next to the image digests it writes, and `make promote-prod` does the same in `prod/admission-policy.yaml`. Both keep the other lines of the file. The body of the pull request says that the API server refuses a pod that breaks a rule, and names under `Not checked` an environment whose `admission-policy/` holds no values file, because no policy checks its pods.
- The `charts` step renders the `admission-policy` chart of `dev` and `prod` a second time with the values those two targets write, and fails when a binding there does not refuse or a binding of this repository does not warn.
- `dev` and `prod` that the local cluster reads from the environment repository with `K8S_ENV_REPO` refuse as well. Their images are pinned by digest.
- `deploy/README.md` says which values warn and which refuse, and how to find a refused pod.

## What we gave up

- The values named `dev` and `prod` in this repository warn, so the render of this repository does not show what AWS does. The gate checks the refusal only in the render of the values that the two targets write.
- The refusal is not proven on a cluster yet. The owner checks it on AWS when the cluster comes up.
- `make deploy-dev` and `make promote-prod` write only `dev` and `prod`. A `platform` or a `staging` directory of the environment repository keeps what it holds.
- A revert of the first deployment that writes the refusal also brings back the warning, until the next deployment.

## When to decide again

- When the run on AWS shows a pod of `dev` or `prod` that a rule refuses and that must run.
- When `platform` or `staging` of the environment repository runs on AWS.

## Links

- [#386](https://github.com/chrysaor/jaypay-rs/issues/386)
- [#338](https://github.com/chrysaor/jaypay-rs/issues/338)
- [0097](archive/0051-0100/0097-the-api-server-checks-every-pod-of-an-environment-against-three-rules.md)
