# 0040. External Secrets Operator fills the Secrets of a cluster on AWS from Secrets Manager

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

Every workload reads its secret values from the Secret `jaypay` of its namespace. `make k8s-up` and `make cluster-up` create that Secret from a file on the machine of the operator. The goal is GitOps, and a Secret that a script creates is not in Git, so Argo CD cannot manage it.

## Options

- External Secrets Operator with AWS Secrets Manager.
- Secrets Store CSI Driver with the AWS provider.
- Sealed Secrets.
- SOPS.
- A script that creates the Secrets, as the local cluster does.

## Decision

The owner decided on 2026-12-04 to manage the secrets of the AWS environment with External Secrets Operator and AWS Secrets Manager, in two steps.

- The stack first comes up on the Secret that the script creates, so that a pod that does not start has one cause less.
- Then the environment declares the Secret in the environment repository, and External Secrets Operator fills it from Secrets Manager.
- The declaration is in Git and no value is.
- The operator reads with a role that reads only the secrets of its cluster.
- The way back to the Secret of the script is described, for the case that the second step fails on its first run.

## What we gave up

- One more component runs in the cluster, and the Secrets of an environment depend on it and on Secrets Manager.
- The local cluster and Compose keep the file, so the two ways to make the Secret both stay.
- A changed value reaches a pod only when the pod starts again.

## When to decide again

- When a workload has to see a rotated value without a restart.
- When an environment runs outside AWS.

## Links

- Issue [#166](https://github.com/chrysaor/jaypay-rs/issues/166)
- [External Secrets Operator, AWS Secrets Manager](https://external-secrets.io/latest/provider/aws-secrets-manager/)
- [EKS Pod Identity](https://docs.aws.amazon.com/eks/latest/userguide/pod-identities.html)
