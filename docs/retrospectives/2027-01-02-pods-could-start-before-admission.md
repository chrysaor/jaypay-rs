# Pods could start before admission rules took effect

## What happened

In isolated kind, a server dry run admitted a Pod with an unpinned image when its native policy existed without the binding. Restoring the binding restored refusal in five trials. This experiment covered native admission only.

## Cause

Cluster handover waited for Kyverno and then released both full ApplicationSets. Argo CD could reconcile the workload before the native rules applied. Checking health later could miss the gap.

## Fix

New sets start with the policy files at a single environment commit. Check the live rules and exercise admission in both namespaces before expanding the sets. Restore branch tracking after the complete inventory converges.

The integrated rehearsal exposed two more problems. Helm could not read absolute paths on the host from its container. The API server also rejected a server-side apply after creation because the existing field manager owned the selector. Pass paths relative to the mounted checkout and use JSON Patch to change only the selector or the three revisions after testing the UID and spec.

## Why the checks missed it

Rendered charts and tests of an already configured cluster assumed that the bindings were present. They could not show which resource arrived first.

## What changed so it is caught next time

Handover tests check missing inputs, refused probes, branch movement and recovery after a partial expansion. The native checks also require a valid Pod to pass and the expected rule to reject each invalid Pod.
