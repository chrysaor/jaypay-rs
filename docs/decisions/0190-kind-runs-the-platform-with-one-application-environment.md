# 0190. Kind runs the platform with one application environment

## Release

0.21.0

## Status

accepted

## Context

The local kind cluster can test a working tree or a candidate from the environment repository. Running several environments at once uses more resources and can reconcile workloads outside the selected test. An older startup path also deleted inactive namespaces and their data.

## Options

- Add the environment repository workloads to the working tree deployment.
- Run the shared platform with one application environment per cluster.

## Decision

Use the second option. With no environment repository configured, kind runs platform and local from the working tree. With both repository variables set, kind runs platform from the working tree and dev from the repository. Startup requires dev workload values in the second mode and stops when the cluster holds resources from an inactive environment.

## What we gave up

Switching modes requires starting a clean kind cluster. Save any required data before deleting the existing cluster.

## When to decide again

Revisit if a local verification needs multiple application environments in one cluster.

## Links

- [#194](https://github.com/chrysaor/jaypay-rs/issues/194)
