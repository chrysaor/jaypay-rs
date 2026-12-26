# 0267. Where the checks against the ledger run waits for a measurement

## Release

0.23.0 (unreleased)

## Status

open

## Context

The three checks against the ledger run as scheduled jobs inside the service that owns the data, [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md): a worker of wallet-service, of remittance-service and of payment-service looks every minute and goes on with the open pass. That worker shares the memory limit of 64 MiB and the pool of ten connections with the requests of the service. Nobody has measured whether a pass over a large table slows the requests, fills the pool or takes the pod to its memory limit.

PostgreSQL gives 197 connections, `max_connections=200` less the 3 it keeps for a superuser, and the workloads of an environment can hold 180 of them while a rollout runs the old and the new pod of each service, see [system-reference.md](../system-reference.md#what-every-service-shares).

## Options

- The checks stay in the service. Nothing new to run, and the requests and the pass share a pod.
- A second Deployment of the same image runs only the checks, and the service runs none. A pass that needs memory or connections takes them from a pod no request reaches. It costs a pod and a pool for each of the three services.
- A Kubernetes CronJob for each check. A pass that outlives its slot and a pause would need the lease and the rules of [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md) again around the CronJob, so it was not built.

## Decision

Not decided. Both of the first two can be run from the same image, so that a measurement on the local cluster compares them on the same data:

- A service started with the command `jobs` migrates its database, starts the check and nothing else, and listens on the management port only. `SCHEDULED_JOBS=apart` makes the service start no check, and `here`, which it is unless set, leaves it as it was. The lease of a pass is the same in both, so instances of both kinds beside each other still run one pass.
- `deploy/envs/local/jobs-apart.yaml` is the one values file of the second option. It names the three services, and for each the chart `service` renders a Deployment `<service>-jobs` with a pool of 2 connections, the smallest a service takes, and the two network policies that let its pods reach PostgreSQL and money-service. No environment reads the file. `make verify` renders `local` with it and fails when the pools do not fit the 197 connections.
- All three checks move together, because one code path and one values file is less to keep than a rule for each service.
- The file asks for one pod of each. With two, as the services of `dev` and `prod` would want, the pools add up to 198 and do not fit: each `<service>-jobs` would hold 6 connections while its rollout runs a third pod.

The second option is chosen when, on the same data and load, the first shows one of these and the second does not: a p99 of the requests more than 20% worse while a pass runs, a pod over 80% of its memory limit or killed for memory, or a caller that got no connection from the pool. A pool of 2 that is too small for a pass rules the second option out.

## What we gave up

Until the measurement, the chart, the render and the service carry a way to run that no environment uses. What loses is deleted: for the second option the template `jobs.yaml`, the values file, the property `jobs` of the schema, the variable in `deployment.yaml`, the render of `measured/local-jobs-apart.json` and its line in `check-deploy.py`, the command `jobs` and `SCHEDULED_JOBS`.

No test starts the binary with `jobs` and looks at its ports, because a test that binds 8080 and 9080 of the machine fails beside any other stack. The command hands `server::work` a database and no routes, and that function listens on the management port only.

Two pods of each check do not fit the connections of today. Choosing the second option for an environment with more than one pod means a smaller pool somewhere or a larger `max_connections` first.

The pods of `<service>-jobs` are not scraped and cannot send telemetry in the local cluster, because the network policies of Prometheus and of the collector name the services. The gauges of a check stay with the service, which reads them from the database.

## When to decide again

When the measurement of [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038) is in.

## Links

- [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038)
- [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md), [0098](archive/0.15.0/0098-a-pool-of-ten-connections-per-service-and-a-wait-of-three-seconds.md)
- [Runbook](../runbooks/scheduled-jobs.md#where-the-checks-run)
