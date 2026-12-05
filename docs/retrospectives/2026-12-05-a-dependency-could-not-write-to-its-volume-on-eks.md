# A dependency could not write to its volume on EKS

## What happened

On the first run on EKS, 2026-12-05, Argo CD synced every Application and five never became healthy. ClickHouse, Grafana and Prometheus restarted with `Permission denied` on their data directory, Kafka exited one second after its start, and otel-collector restarted because ClickHouse did not answer. The services, Keycloak and Vault ran.

## Cause

Two causes, both from the volume.

The pods of a dependency run as a user that is not root, and the StatefulSets of `deploy/charts/dependency` set no `fsGroup`. The EBS CSI driver formats a volume and mounts it with root as its owner and no write permission for others. Kubernetes changes the group of a volume only when the pod names an `fsGroup`.

Kafka failed for another reason, which showed once it could write: `Found directory /var/lib/kafka/data/lost+found, 'lost+found' is not in the form of topic-partition`. An EBS volume is an ext4 file system with `lost+found` at its root, and `KAFKA_LOG_DIRS` named the root of the volume.

## Fix

The pod of a dependency sets `fsGroup` to its group and `fsGroupChangePolicy: OnRootMismatch`, so Kubernetes gives the volume to that group at the first mount and does not walk it again at every start. Kafka keeps its logs in the directory `logs` of its volume.

A StatefulSet does not replace a pod that never became ready, so each failing pod was deleted once after the change.

## Why the checks missed it

`make k8s-up` and `make k8s-smoke` run on kind, whose local-path provisioner creates each volume as a directory that everyone may write. A pod of any user writes there. The gate compared the user, the group and the read-only root of a pod with `compose.yaml`, and Compose has no counterpart of `fsGroup`, because a named volume takes the owner of the directory in the image. Nothing ran the charts on a storage driver that mounts a volume as root before this day.

## What changed so it is caught next time

`scripts/check-deploy.py` fails when a StatefulSet claims a volume and its pods set no `fsGroup` equal to their group, and `make verify-selftest` removes the line and expects that failure. The check reads the rendered charts, so it holds without a cluster. It covers this one difference between the storage of kind and of EKS and no other: nothing in the gate knows that a file system has `lost+found`.
