# 0016. The local cluster runs on kind instead of minikube

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

`scripts/k8s.sh` started a minikube profile with the Docker runtime, loaded the working tree images into the Docker of its node and deleted the profile. The owner uses kind in another project and asked on 2026-12-01 whether this one can use it too. The issue asked for a comparison on this stack: the time to a ready cluster, how the images get to the node, and memory.

Measured on 2026-12-02 on one machine, from no cluster, with every service on its Rust image. minikube was measured once, and kind three times for `make k8s-up`, the third with the restart of containerd that sets its limit on open files:

| | minikube v1.35.0 | kind v0.33.0 |
| --- | --- | --- |
| `make k8s-up` | 383 s | 286 s, 271 s and 283 s |
| of which until every dependency is healthy, counted from the start of the cluster | 298 s | 204 s, 184 s and 187 s |
| `make k8s-smoke` | 352 s, passed | 342 s, passed |
| `make k8s-down` | 5 s | 4 s |
| Memory of the node right after `make k8s-up` | 7.7 GiB | 6.3 GiB |
| Memory of the node right after `make k8s-smoke` | 8.0 GiB | 6.8 GiB |

Both pull the nine dependency images into a new node, so the times include the network.

## Options

- Stay on minikube. It brings addons, and its node with the Docker runtime takes an image without a copy into another store.
- Move to kind. The issue names that it starts faster, runs several nodes from one config file and is common in GitHub Actions.

## Decision

- The owner chose kind after the comparison.
- `make k8s-up` creates the kind cluster `jaypay`, one node of Kubernetes v1.32.0, and `make k8s-down` deletes it. The kubeconfig stays in `build/k8s/kubeconfig`, and its context is `kind-jaypay`, which `scripts/k8s.sh` hands to the smoke test and the policy check.
- The node runs containerd. `make k8s-up` pulls the dependency images with `crictl`, imports the working tree images with `ctr` and tags them, and keeps the id of each imported image in the node, so a second run loads only what was built again.
- kindnet, which kind installs, enforces the NetworkPolicies. `make k8s-smoke` and `make k8s-policy-check` pass on it.
- `make k8s-up` sets `LimitNOFILE=1048576` for the containerd of the node and restarts it before anything is deployed. kind leaves that limit open, so a process in a pod got 1073741816 open files, and the busybox `nc` of the Prometheus image was killed by a segmentation fault at that limit right after it connected. The same image fails the same way in Docker with that limit and works with 1048576.
- The policy check reports a tool that a fault killed as `crashed` and fails, where it reported `closed`. That is how it read eight open connections from Prometheus as closed.
- The Collector DaemonSet no longer mounts `/var/lib/docker/containers`, which a containerd node does not have. It reads `/var/log/pods` only. This removes the limit that [decision 0004](0004-collector-reads-the-stdout-of-rust-services.md) lists.
- `K8S_CPUS` and `K8S_MEMORY` are gone, because the node is a container without a limit.
- The charts and `deploy/envs` are unchanged.

## What we gave up

- The node has no memory limit of its own, so nothing stops the cluster from taking the whole Docker VM. minikube refused to start a node larger than the VM.
- The limit on open files is set by `scripts/k8s.sh` inside the node after kind created it, with a restart of containerd, because the configuration of kind has no field for it.
- The id of an imported image is a file in the node that `scripts/k8s.sh` writes. An image imported by hand is loaded again by the next `make k8s-up`.
- No workflow starts the cluster yet, and the cluster has one node. Whether CI runs the cluster smoke test and whether the failure drills of #24 use several nodes is not decided here.

## When to decide again

When the cluster needs something kind does not bring, or when CI is to run the cluster smoke test.

## Links

- Issue [#57](https://github.com/chrysaor/jaypay-rs/issues/57)
- Decision [0004](0004-collector-reads-the-stdout-of-rust-services.md)
