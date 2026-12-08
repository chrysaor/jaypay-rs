# 0097. The API server checks every pod of an environment against three rules, and warns before it refuses

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

`make verify STEPS=charts` checks that every workload of our charts runs an image pinned by digest, does not run as root and has a memory limit. [#338](https://github.com/chrysaor/jaypay-rs/issues/338) says that nothing checks a resource that reaches the cluster another way, by hand or from a chart that skipped the check, and that the cluster accepts it.

## Options

The issue named one way: a ValidatingAdmissionPolicy, which the API server evaluates itself, with no webhook and no new component. It is stable since Kubernetes 1.30, and the cluster on AWS and the local cluster run 1.36.

The issue left open where the policies live, how Argo CD may create them and how the rules are tested.

## Decision

- A chart `admission-policy` renders three policies and three bindings for an environment, one of each for a rule: `pinned-image`, `non-root` and `memory-limit`. An environment gets them like any workload, from `deploy/envs/<env>/admission-policy.yaml` and `deploy/envs/<env>/admission-policy/pods.yaml`, in `local`, `dev`, `prod` and `platform`.
- A policy and a binding are cluster-scoped, and one cluster holds the four environments. Each is named `jaypay-<namespace>-<rule>`, so no two environments write the same object, and its binding selects the one namespace by the label `kubernetes.io/metadata.name`. The gate fails when two environments render the same name.
- The AppProject of an environment allowed no cluster-scoped resource. It now allows the two kinds of `admissionregistration.k8s.io`, and only the names `jaypay-<namespace>-*`.
- The namespaces of Argo CD, Envoy Gateway and the External Secrets Operator are not bound, because their installs are not ours, as the issue says. The proxies of a Gateway run in `envoy-gateway-system`.
- The rules look at containers, init containers and ephemeral containers, and match `pods` and `pods/ephemeralcontainers`. The memory rule leaves out ephemeral containers, which cannot set resources.
- The action is a value, `validationActions`. Every environment starts with `[Warn, Audit]`, as the issue says. The second step of the issue sets `[Deny, Audit]` after a run of `make k8s-up` and `make k8s-smoke` shows no warning.
- `unpinnedImages` lists image name prefixes that need no digest. It is empty in every environment.
- The gate renders the policies, checks them against the Kubernetes schema and checks their names, their bindings and their match rules. No tool of the gate evaluates CEL, and none was added. `scripts/admission-check.py` runs against a cluster: it reads the type check of the API server from the status of each policy, sends a pod that keeps the rules and one pod for each rule that breaks it with `kubectl apply --dry-run=server`, and expects the warning or the refusal that the binding of the cluster names. `make k8s-smoke` runs it at its end.

The expressions follow the Kubernetes page on the Validating Admission Policy, https://kubernetes.io/docs/reference/access-authn-authz/validating-admission-policy/, read on 2026-12-07: `has()` before every optional field, `variables` for the three lists of containers, a `message` for each validation, and `validationActions` where `Deny` and `Warn` do not go together.

## What we gave up

- Nothing is refused yet. A pod that breaks a rule runs, with a warning to whoever sent it and an annotation in the audit event.
- A service and a site of the local cluster run `localhost/jaypay-rs-<workload>:working-tree`, which has no digest, and get the warning of `pinned-image` at every start. The same holds for `traffic-generator`. With `Deny` they do not start unless `unpinnedImages` names `localhost/jaypay-rs-`, which lets any image of that name through.
- The expressions are checked only on a running cluster. The gate cannot say that an expression is wrong.
- A policy sees the request only and cannot ask a registry, so it does not check the signature of an image. The issue leaves that to [#20](https://github.com/chrysaor/jaypay-rs/issues/20).

## When to decide again

- When a run of `make k8s-up` and `make k8s-smoke` shows no warning but that of the working tree images: whether `local` denies with `unpinnedImages`, or keeps warning.
- When a namespace gets pods that an install of somebody else creates.
