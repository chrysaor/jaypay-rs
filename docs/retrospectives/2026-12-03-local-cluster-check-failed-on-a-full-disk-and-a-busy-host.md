# The local cluster check failed five times on a full disk and a busy host

## What happened

On 2026-12-02 the change of [#66](https://github.com/chrysaor/jaypay-rs/issues/66) was checked on the local cluster. `make k8s-up` failed three times with `deployment "argocd-repo-server" exceeded its progress deadline`. After `docker image prune` it passed, and `make k8s-smoke` then failed twice with HTTP 504, on the sign-in of the VIEWER account and on the sign-in of member 1. The next two runs passed with nothing changed in the branch. Nothing reached `develop`, but the branch waited a day, because a check that fails and then passes says nothing about the change.

## Cause

Two causes, and neither is the change.

**The disk.** The data disk of the Docker VM held 87 of 98 GiB, 657 images that earlier builds had left. A cluster takes 9.4 GiB of it, the node, the images it pulls and the 33 images `make k8s-up` loads. With 5.9 GiB left the disk filled while the cluster started. Filling the disk to the same 5.9 GiB on 2026-12-03 reproduced it: the disk reached 100%, and `argocd-repo-server` ended in `CrashLoopBackOff` with `failed to initialize the repo service: mkdir /tmp/_argocd-repo: no space left on device`.

**The host.** In both failed smokes the whole node stalled, not one service: the readiness probes of PostgreSQL, Keycloak, Vault, the gateway, Argo CD and the API server timed out in the 30 seconds before the 504, the load average of the VM was 48 on 6 CPUs, and its CPU pressure was 35% with no memory or I/O pressure. Each condition that differed between the failed and the passed runs was then set on purpose on 2026-12-03, with the load sampled every 30 seconds:

| Condition | `make k8s-smoke` |
| --- | --- |
| 23 containers left by killed `java_schema` tests, 7 of them Java services, where the failed runs had 9 | passed in 5 minutes 51 seconds |
| 14 processes that each take a CPU of the host, which has 14 | passed in 10 minutes 14 seconds |
| 18 GiB of host memory taken, the host swap grown from 6.7 to 20.6 GB and the memory of the VM that stays in RAM down from 9.8 to 4.4 GB | passed in 5 minutes 41 seconds |
| 56 processes that each take a CPU of the host | failed after 61 seconds with HTTP 503 `BANK_ACCOUNT_NOT_CONFIRMED`, the CPU pressure of the VM at 52% and no memory or I/O pressure |
| Nothing, right after the 56 processes were stopped | passed in 5 minutes 1 second |

So the leftover containers and the host memory are ruled out, and a host whose CPUs are taken stalls the node in the way the failed runs showed, with a failure that moves from step to step. What took the CPUs on 2026-12-02 was not recorded. The journal of the VM shows that nothing but the cluster started a container in that half hour. The record of another session on the same machine shows a full `npx vitest run` of another project at 16:25:42 and at 16:37:21 UTC, with a type check and a lint between them, and the two smokes failed at 16:27 and 16:37. That session ran nothing from 16:40 to 17:03, when the two smokes passed. This is the likely source and not a proven one: 14 busy processes alone did not fail the smoke.

## Why the checks missed it

kind sets the eviction thresholds of the kubelet to 0%, so the node never reports `DiskPressure` and nothing names the disk. The pod that fails first is whichever writes first, and `make k8s-up` reported only the rollout that timed out.

The smoke reports the request that failed, and a 504 from the gateway reads like a fault of Keycloak or of the change. The stall of the node shows only in the events of the cluster and in the load of the VM, which nothing prints.

## Fix

- `make k8s-up` measures the disk Docker has left before it creates the cluster and stops with `Docker has <n> GiB of disk left and the cluster needs 12` when it is less. `scripts/test_k8s_disk.py` covers it.
- Nothing in the repository changes for the busy host. The smoke was not made slower or more patient for it.

## What changed so it is caught next time

- A disk too full for the cluster fails in the first seconds with the reason, instead of a rollout that times out after ten minutes.
- When a cluster check fails on a request that timed out, read `uptime` on the host and `kubectl get events --all-namespaces` before the change is suspected: probes that time out across namespaces mean the node stalled. Run the check again when the host is idle.
- A cause is ruled out by setting it on purpose. The first note on #66 named the leftover containers and the wait after `make k8s-up`, and neither held.
