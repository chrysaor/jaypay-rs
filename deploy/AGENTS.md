# Rules for a review in deploy

[README.md](README.md) describes the charts and the environments, and the root [AGENTS.md](../AGENTS.md) holds the rules of every review. The gate already compares the security context, the memory limits, the images and the network policies with `infra/docker/compose.yaml`, so leave those out.

## Code Review Rules

### Rollout and availability

- The old and the new version of a service run side by side during a rollout, and the old one runs again after a rollback. Report a value, a topic, a route or a switch that only one of them understands.
- Readiness may depend on the database of the service. Liveness depends on nothing outside the process, because a dependency that is down would otherwise restart every pod at once.
- A pod that stops finishes the requests it took. Report a grace period shorter than the longest request or worker step.
- A workload that gets more than one replica also gets a spread over nodes or zones and a PodDisruptionBudget that still lets a node drain. A budget that allows no disruption blocks every upgrade.
- A changed ConfigMap or Secret reaches the running pods. Report a change that waits for a restart nobody triggers.

### What Argo CD does with a change

- Argo CD prunes what an environment no longer renders. Report a rename or a removal of a StatefulSet, a volume claim or a namespace that loses data, and a change of an immutable field that cannot be applied. Safe path: say in the PR how the data moves.
- The charts render no Secret, and a value in `deploy/envs` is public. Report a credential, an account id or an address of a real environment.

### Access

- A route that becomes reachable from outside is meant to be. Report a new gateway route without a token check or a rate limit, and a management port, an admin console or a database that a Service or a listener exposes.
- An identity header comes only from the gateway. Report a listener or a route that passes one from the client.
- A workload gets an AWS permission through the Pod Identity of its own service account, not through the role of the node, and a token of the Kubernetes API only when it calls that API.
- An exception of a policy names one workload and the reason. Report one that covers a whole namespace.
