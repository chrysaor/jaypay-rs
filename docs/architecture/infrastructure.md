# Infrastructure

What runs where: the local stacks, the cluster and what Terraform creates on AWS. The detail is in the [Terraform guide](../../infra/terraform/README.md), the [deployment guide](../../deploy/README.md) and [cluster state](../cluster-state.md). The root module of each environment, its values and its state are in the private infrastructure repository. This page names no account, no address and no value of an environment.

## Current Architecture

```mermaid
flowchart TB
  subgraph local[A machine]
    compose[Compose: every workload]
    kind[kind cluster with Argo CD]
  end
  subgraph aws[AWS, Tokyo]
    lb[Load balancer, certificate, DNS] --> eks[EKS: services, sites, gateway, Kafka, Keycloak, observability]
    eks --> aurora[(Aurora PostgreSQL Serverless v2)]
    sm[Secrets Manager] --> eks
  end
  tf[Terraform modules of this repository] --> aws
```

Current.

| Layer | What it is | Defined in |
| --- | --- | --- |
| Compose | Every workload on one machine, each with a memory limit | `infra/docker/compose.yaml` |
| Local cluster | kind with Argo CD reading the working tree or the environment repository | `make k8s-up`, `deploy/envs` |
| Network | A VPC over two zones, public and private subnets, a NAT gateway in each zone | `modules/network` |
| Cluster | EKS with one managed node group | `modules/cluster` |
| Database | Aurora PostgreSQL Serverless v2, which pauses without a connection, on PostgreSQL 18 | `modules/database` |
| Secrets | Secrets Manager, read by External Secrets Operator through a role | `modules/secrets` |
| Sites | A certificate, a load balancer and the DNS records | `modules/sites` |
| Access of CI | Roles that GitHub Actions takes without a stored key | `modules/ci-roles` |
| State | One S3 bucket for the state of every environment | `modules/state-bucket` |

- **Who applies**: a person. An agent reads, checks and plans.
- **Inside the cluster**: Kafka, Keycloak, ClickHouse, Prometheus, Alertmanager and Grafana run from one chart. On AWS the database is outside the cluster.
- **What is not in git**: the data in the volumes. [Cluster state](../cluster-state.md) has a row for each volume.
- **Memory**: a container over its limit swaps on Compose and is killed on Kubernetes, so a new workload or a changed limit is tried on the local cluster before the merge.

## Assessment

| Capability | State | Evidence and scope |
| --- | --- | --- |
| The modules are valid and their tests pass without an account | Verified | The `terraform` step: `fmt`, `validate` and `test` against a mocked provider |
| Compose and the charts run the same workloads with the same limits | Verified | The `charts` step compares them |
| The pools of every service fit the connections of PostgreSQL, also during a rollout | Verified | `scripts/verify/database_connections.py` in the gate |
| Every volume of an environment is described | Verified | The `docs` step fails for a volume without a row in [cluster state](../cluster-state.md) |
| An environment runs on AWS | Implemented | `dev`. The [retrospectives](../retrospectives/README.md) of 2026-12-05 and 2026-12-06 are from its first runs |
| A second environment | Not Implemented | `staging` and `prod` hold no workload |
| The data volumes are copied | Not Implemented | The Gaps of [cluster state](../cluster-state.md#gaps). [#240](https://github.com/chrysaor/jaypay-rs/issues/240) plans the restore |
| The loss of a zone or a region is survived | Not Implemented | No issue yet |
| What a setup costs is compared with what it carries | Planned | [#242](https://github.com/chrysaor/jaypay-rs/issues/242) |
| The admin console answers only inside the network | Planned | [#192](https://github.com/chrysaor/jaypay-rs/issues/192) |

## Target Architecture

- The environment repository brings `dev` up and down by a workflow, [#129](https://github.com/chrysaor/jaypay-rs/issues/129), and the Terraform repository names its environment in every run, [#223](https://github.com/chrysaor/jaypay-rs/issues/223).
- EKS enforces the NetworkPolicy, [#202](https://github.com/chrysaor/jaypay-rs/issues/202).
- A restore to a point in time is drilled, [#240](https://github.com/chrysaor/jaypay-rs/issues/240).
- Proposed, not decided: when `staging` and `prod` get a cluster, and a benchmark of cost against load, [#242](https://github.com/chrysaor/jaypay-rs/issues/242).

## Architecture Evolution

| Release | Change | Record |
| --- | --- | --- |
| 0.10.0 | The local cluster runs on kind | [0016](../decisions/archive/0.10.0/0016-the-local-cluster-runs-on-kind.md) |
| 0.12.0 | Terraform state lives in S3, and the environments in their own repository | [0027](../decisions/archive/0.12.0/0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md) |
| 0.13.0 | The databases on AWS run on Aurora Serverless v2, and everything runs PostgreSQL 18 | [0036](../decisions/archive/0.13.0/0036-the-databases-on-aws-run-on-aurora-serverless-v2-and-everything-runs-postgresql-18.md) |
| 0.14.0 | External Secrets Operator fills the Secrets, and Terraform owns the load balancer and the DNS records | [0040](../decisions/archive/0.14.0/0040-external-secrets-operator-fills-the-secrets-of-a-cluster-on-aws-from-secrets-manager.md), [0041](../decisions/archive/0.14.0/0041-terraform-owns-the-load-balancer-and-the-dns-records-of-the-sites.md) |
| 0.14.0 | The Terraform repository reads the modules by version | [0047](../decisions/archive/0.14.0/0047-the-terraform-repository-reads-the-modules-by-version.md) |
| 0.16.0 | A NAT gateway in each zone | [0102](../decisions/archive/0.16.0/0102-a-nat-gateway-in-each-zone.md) |
| 0.17.0 | PostgreSQL runs without JIT | [0120](../decisions/archive/0.17.0/0120-postgresql-runs-without-jit.md) |

## Next Steps

- [#202](https://github.com/chrysaor/jaypay-rs/issues/202): the network policy on EKS.
- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): copies of the data and a restore.
- [#129](https://github.com/chrysaor/jaypay-rs/issues/129) and [#223](https://github.com/chrysaor/jaypay-rs/issues/223): the two private repositories.
- [#242](https://github.com/chrysaor/jaypay-rs/issues/242): cost against load.
