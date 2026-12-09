# database

An Aurora PostgreSQL Serverless v2 cluster that pauses without a connection.

## What it creates

An Aurora PostgreSQL cluster with one Serverless v2 instance, see decision [0036](../../../../docs/decisions/archive/0001-0050/0036-the-databases-on-aws-run-on-aurora-serverless-v2-and-everything-runs-postgresql-18.md):

- the version in `engine_version`, the one the tests and the Compose stack run
- capacity from 0 to 2 ACU unless `capacity` says otherwise. At a minimum of 0 the instance pauses after `pause_after_seconds`, 300, without a connection, and the first connection after that waits until it runs again
- in the given subnets, without a public address, and reachable on port 5432 only from the security groups in `clients`, which are the nodes of the cluster
- storage encrypted with a KMS key of the module, which rotates every year and goes 7 days after a destroy, the backups of `backup_days`, 7, Performance Insights for 7 days under the same key, a cluster parameter group of the major version that turns `jit` off, and a password of the administrator that AWS creates, keeps in Secrets Manager and rotates. The output `administrator_secret` is the ARN of that secret
- `kept_after_destroy`, true unless the environment says otherwise, protects the cluster against deletion and takes a last snapshot. The environment of a trial sets it to false, so that `terraform destroy` removes the cluster and leaves nothing

## What it does not create

- The module creates no database inside the cluster. The release `databases` of the environment creates one for each service, as `infra/docker/postgres/initdb.d/01-databases.sql` lists them, from inside the network, see [A database outside the cluster](../../../../deploy/README.md#a-database-outside-the-cluster).
- No password is in the configuration or in the state.
- It creates one instance and no reader.

## Connections and cost

Aurora refuses a connection without TLS, so every workload connects with the certificate authority in `deploy/authorities`.

Every service keeps a pool of connections open and polls its outbox, its deadlines and the ledger, so the instance never pauses while the workloads run. Scale the workloads to zero, or destroy the cluster, for the capacity to cost nothing. The storage and the backups cost money while the cluster exists, paused or not.

## Example

From [examples/environment](../../examples/environment/main.tf), which is the environment of a trial:

```hcl
module "database" {
  source = "../../modules/database"

  name               = "jaypay-dev"
  engine_version     = "18.4"
  network            = module.network.id
  subnets            = module.network.private_subnets
  clients            = { nodes = module.cluster.security_group }
  kept_after_destroy = false
}
```

<!-- BEGIN_TF_DOCS -->
## Inputs

| Name | Description | Type | Default | Required |
| ---- | ----------- | ---- | ------- | :------: |
| name | The identifier of the Aurora cluster and the name of its subnet group. The names of its instance, its security group and its last snapshot start with it. | `string` | n/a | yes |
| engine\_version | The major and the minor version of PostgreSQL, such as 18.4. | `string` | n/a | yes |
| network | The id of the VPC that holds the security group of the database. | `string` | n/a | yes |
| subnets | The ids of the subnets of the database, in at least two availability zones. | `list(string)` | n/a | yes |
| clients | The ids of the security groups that reach the database on port 5432. The key of each names the client in the description of its rule. | `map(string)` | n/a | yes |
| administrator | The user name of the administrator of the database. | `string` | `"jaypay"` | no |
| capacity | The lowest and the highest capacity in ACU, and the seconds without a connection after which the instance pauses when the lowest capacity is 0. | <pre>object({<br/>    min                 = optional(number, 0)<br/>    max                 = optional(number, 2)<br/>    pause_after_seconds = optional(number, 300)<br/>  })</pre> | `{}` | no |
| kept\_after\_destroy | Whether the cluster is protected against deletion and leaves a last snapshot. With false, `terraform destroy` removes it and leaves no snapshot. | `bool` | `true` | no |
| backup\_days | The number of days the backups are kept. | `number` | `7` | no |

## Outputs

| Name | Description |
| ---- | ----------- |
| endpoint | The address of the writer of the cluster. |
| port | The port of the database. |
| administrator | The user name of the administrator of the database. |
| administrator\_secret | The ARN of the secret in Secrets Manager in which AWS keeps the password of the administrator. |
| security\_group | The id of the security group of the database. |
<!-- END_TF_DOCS -->
