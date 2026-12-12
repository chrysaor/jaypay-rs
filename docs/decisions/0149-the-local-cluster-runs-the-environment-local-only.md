# 0149. The local cluster runs the environment local only

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

`make k8s-up` brought up `platform`, `local`, `dev` and `prod` on the one kind node of the Docker VM, about 90 pods on 6 CPUs. On 2026-12-12 the node took over 500% CPU, the CPU requests of the node passed its capacity and `make k8s-smoke` failed on timeouts of the gateway. The owner decided on 2026-12-12 that the local cluster runs `local` only, [#574](https://github.com/chrysaor/jaypay-rs/issues/574).

## Options

- Keep the three environments and give the Docker VM more CPUs.
- Run `local` only, and `dev` and `prod` with the environment repository.

## Decision

- `make k8s-up` brings up `platform` and `local`. `make k8s-smoke`, `make k8s-policy-check` and `make k8s-admission-check` work on the environments that run.
- With `K8S_ENV_REPO`, `dev` and `prod` come up too and read the environment repository, as before.
- Without it, `make k8s-up` removes `dev` and `prod` from a cluster that still runs them.
- `make verify STEPS=charts` keeps rendering and checking the values of every environment.

## What we gave up

- A value of `dev` or `prod` that renders and passes the schema but fails at runtime is found only with `K8S_ENV_REPO` or on AWS.
