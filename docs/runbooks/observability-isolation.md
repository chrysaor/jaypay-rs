# Observability isolation by environment

Each cluster runs one workload environment. Its `platform` namespace hosts Prometheus, Grafana, Alertmanager, ClickHouse and the OpenTelemetry Collector for that cluster.

| Cluster workload | Selection | Prometheus retention |
| --- | --- | --- |
| Local | Kind from the working tree | 3 days |
| Dev | Kind with the environment repository or an external cluster with `K8S_ENVIRONMENT=dev` | 7 days |
| Prod | External cluster with `K8S_ENVIRONMENT=prod` | 35 days |

Compose retains 3 days. The bootstrap supports Local, Dev and Prod.

## Prepare a transition

1. Match the cluster context, workload namespace and platform values. The first bootstrap binds the new `platform` namespace to its workload with `jaypay.io/environment`. Stop if this label is missing on an existing namespace or claim, or differs from the intended environment. Do not relabel old data to bypass the check. Confirm the environment on the telemetry claims and record their volume IDs. Keep historical evidence and backups under the original access policy.
2. For the external environment repository, prepare a separate reviewed change that removes `scrapeNamespaces` and pins a compatible chart revision. Fetch that revision in the local source checkout before bootstrap. The preflight reads its dependency schema and refuses a missing or unsupported revision. Apply it through the approved deployment process. Verify that Grafana and Alertmanager point to the selected cluster's endpoints. Check that alert receiver credentials and test destinations belong to that environment.
3. Treat an unlabelled, mismatched or previously shared telemetry volume as historical. Preserve it for restricted review. Provision fresh environment-bound storage when the old volume cannot prove its origin.
4. Estimate disk usage from observed ingestion and current TSDB size. Include head data, the WAL and space for compaction. The default 1 GiB claim does not establish that 35 days fit. Check free space and oldest available samples during the retention trial.

## Verify after sync

- Compare the rendered Service addresses and network policy with the live Prometheus targets. The application job must contain the selected workload environment only. In Dev, also verify discovery of every ready payment Pod. Confirm that the gateway metrics targets belong to the selected workload.
- Query Grafana's configured data sources for workload namespace labels, including with the dashboard environment filter cleared. Verify that the Collector receives and exports only the intended workload and cluster platform telemetry. Check for inherited samples from another environment.
- Send an isolated synthetic alert and verify its destination and environment label. Check that another environment's Grafana, monitoring identity and alert receivers cannot read or receive this cluster's signals.
- Record the image digest, observation window, sample coverage per replica, missing intervals and oldest retained timestamp. A retention setting by itself supplies no 28-day evidence. Dev supports rehearsal. A Prod decision needs evidence from Prod and a complete measurement window.

## Restore and verify again

Restore in an isolated cluster with the same environment mapping and verify the source and ownership of each volume before attaching it. Apply the pinned charts, inspect the targets and repeat the data source and alert checks. Compare the oldest and newest recovered samples with the inventory. Record the time until monitoring returns and the interval of data lost, including gaps in SLO evidence. Resume using the restored metrics as release evidence only after that evidence meets the coverage and freshness checks.

The [volume inventory](../cluster-state.md) records what can be rebuilt and what needs an environment-owned backup.
