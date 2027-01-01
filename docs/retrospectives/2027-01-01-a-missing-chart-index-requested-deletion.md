# A missing chart index requested deletion of the applications

## What happened

During an isolated rehearsal we removed the Dev chart index from a synthetic repository. The ApplicationSet controller tried to delete existing Applications. The test account lacked permission to delete them. No live environment was involved.

## Cause

The matrix pairs one chart index with each workload file. Without the index it generates no pairs. The default policy allows the controller to remove Applications missing from its output.

## Fix

External ApplicationSets allow creation and updates while retaining Applications that disappear from the generated list. An operator must review a planned removal separately. Each Application still prunes resources within its chart.

## Why the checks missed it

The chart checks covered the generator and its sources. They did not check the deletion policy. A handover also counted healthy applications without checking which workload each one represented.

## What changed so it is caught next time

The chart gate checks the policy. A self-test restores automatic deletion and expects rejection. Handover checks application identities and sources. The optional candidate comparison in the [deployment guide](../../deploy/README.md#compare-gitops-rules-without-applying-them) detects missing inputs and chart moves before merge. The controller can report success with an empty generator, so health alone is insufficient.
