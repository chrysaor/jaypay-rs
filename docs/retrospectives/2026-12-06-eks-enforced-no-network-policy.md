# The EKS cluster enforced no NetworkPolicy

## What happened

On the first run on AWS, on 2026-12-06, the values of `platform` in the environment repository let only pods of the namespace `development` send telemetry to the Collector. The applications ran in the namespace `staging`, and their telemetry arrived. The cluster held 24 NetworkPolicy objects and enforced none of them.

## Cause

The `vpc-cni` add-on of EKS enforces NetworkPolicy only when its configuration sets `enableNetworkPolicy`. The module `cluster` installed the add-on without a configuration, and its node agent ran with `--enable-network-policy=false`.

## Fix

The module gives the add-on `enableNetworkPolicy`, and a test of the module fails without it.

## Why the checks missed it

`make k8s-smoke` checks on kind that a call outside the policies is refused, and kind enforces them with Calico. No check ran against an EKS cluster, and `terraform test` plans the module without asking what its add-ons do by default. A NetworkPolicy that nothing enforces is accepted and listed like any other.

## What changed so it is caught next time

The test `the_network_plugin_enforces_network_policies` of the module. It covers the setting, not its effect: a check on the running cluster that a forbidden call is refused is still open in [#202](https://github.com/chrysaor/jaypay-rs/issues/202).

## What an operator does with a cluster that ran the code

Apply the module again. The policies were never enforced on EKS, so a call they forget fails from then on. Watch the workloads after the apply.
