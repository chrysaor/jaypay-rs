# Terraform

```
infra/terraform/
  modules/
    state-bucket/   the S3 bucket that holds the Terraform state of every environment
    network/        a VPC over two availability zones with public and private subnets and a NAT gateway in each zone
    cluster/        an EKS cluster with one managed node group
    database/       an Aurora PostgreSQL Serverless v2 cluster that pauses without a connection
    secrets/        the secrets of the environments in Secrets Manager, and the role with which External Secrets Operator reads them
    sites/          a certificate, a load balancer and the DNS records that put the three sites on a domain over HTTPS
    ci-roles/       the roles with which GitHub Actions plans and applies an environment, without a stored key
  examples/
    bootstrap/      a root module that creates the state bucket
    environment/    a root module of one environment, with its state in that bucket
```

This repository holds modules and examples only. They name no account, and the bucket name in them is a placeholder. The root module of each environment, its backend and its values live in the private Terraform repository, chrysaor/jaypay-rs-infra, which holds a copy of the modules here in its `modules/` and records the commit the copy came from, see decisions [0027](../../docs/decisions/archive/0001-0050/0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md) and [0042](../../docs/decisions/archive/0001-0050/0042-a-terraform-repository-holds-the-environments-and-a-copy-of-the-modules.md).

`examples/environment` configures the AWS provider and the backend and creates the network, the cluster, the database and the secrets. The examples name the region Tokyo, `ap-northeast-1`.

## Checks without credentials

`make verify STEPS=terraform` runs `fmt -check` on the whole directory and `init -backend=false`, `validate` and `test` on every module and every example, from the official image. The tests of a module run against a mocked provider. CI runs the same step.

## The state bucket

`modules/state-bucket` creates one bucket for the state of every environment:

- versioning, so an earlier state can be restored
- encryption with a KMS key of its own, which rotates every year
- public access blocked in all four ways
- a bucket policy that denies every request without TLS
- `prevent_destroy`, so `terraform destroy` fails for the bucket

Each environment has its own state under the key `jaypay/<environment>/terraform.tfstate`. The lock is the object `terraform.tfstate.tflock` next to it, written by `use_lockfile`, which needs Terraform 1.10. There is no DynamoDB table.

For each environment the module also creates an IAM policy that allows listing, reading and writing that one state and its lock and the use of the key, and no state of another environment. Attach it to the person or the CI role that applies the environment. The output `policies` holds the ARNs.

## The network

`modules/network` creates a VPC, `10.0.0.0/16` unless `cidr` says otherwise, over the availability zones in `zones`:

- a public and a private subnet in each zone, each a sixteenth of the network, the public ones from the lower half and the private ones from the upper half
- one internet gateway, and in each zone a NAT gateway with its address in the public subnet and a route table for the private subnet, so a private subnet leaves through the gateway of its own zone. A zone that fails takes only its own way out
- no subnet gives an instance a public address
- the default security group without a rule
- a flow log of all traffic in a log group of the module, kept for `log_retention_days`, 7, and encrypted with a KMS key that only CloudWatch Logs uses for that group
- the tags by which the cluster named in `cluster` finds the subnets for its load balancers

## The cluster

`modules/cluster` creates an EKS cluster in the subnets it is given, which are the private ones of the network:

- the API answers inside the network and, from outside, only to the address blocks in `api_access`. `0.0.0.0/0` is refused
- access through access entries, not the `aws-auth` ConfigMap. The principal that applies is an administrator, and so is every ARN in `administrators`
- the Kubernetes secrets encrypted with a KMS key of the cluster
- the `vpc-cni` add-on with `enableNetworkPolicy`, because the add-on enforces no NetworkPolicy by default and a cluster then lets every pod reach every other
- the five logs of the control plane, `api`, `audit`, `authenticator`, `controllerManager` and `scheduler`, encrypted with a KMS key that only CloudWatch Logs uses for that group, in a log group of the module, kept for `log_retention_days`, 7
- one managed node group with a fixed number of on-demand nodes, whose role may only join the cluster, run the network plugin and pull images
- the add-ons `vpc-cni`, `kube-proxy`, `coredns`, `eks-pod-identity-agent` and `aws-ebs-csi-driver`. The volume driver gets its rights through pod identity. The cluster has no default storage class: the environment creates one for `ebs.csi.aws.com` before the charts ask for a volume

The output `security_group` is the security group of the cluster, for a database that only the nodes may reach, and `node_autoscaling_group` the group of the nodes, for a load balancer whose targets they are.

## The database

`modules/database` creates an Aurora PostgreSQL cluster with one Serverless v2 instance, see decision [0036](../../docs/decisions/archive/0001-0050/0036-the-databases-on-aws-run-on-aurora-serverless-v2-and-everything-runs-postgresql-18.md):

- the version in `engine_version`, the one the tests and the Compose stack run
- capacity from 0 to 2 ACU unless `capacity` says otherwise. At a minimum of 0 the instance pauses after `pause_after_seconds`, 300, without a connection, and the first connection after that waits until it runs again
- in the given subnets, without a public address, and reachable on port 5432 only from the security groups in `clients`, which are the nodes of the cluster
- storage encrypted with a KMS key of the module, which rotates every year and goes 7 days after a destroy, the backups of `backup_days`, 7, Performance Insights for 7 days under the same key, and a password of the administrator that AWS creates, keeps in Secrets Manager and rotates. The output `administrator_secret` is the ARN of that secret. No password is in the configuration or in the state
- `kept_after_destroy`, true unless the environment says otherwise, protects the cluster against deletion and takes a last snapshot. The environment of a trial sets it to false, so that `terraform destroy` removes the cluster and leaves nothing

The module creates no database inside the cluster. The release `databases` of the environment creates one for each service, as `infra/docker/postgres/initdb.d/01-databases.sql` lists them, from inside the network, see [A database outside the cluster](../../deploy/README.md#a-database-outside-the-cluster). Aurora refuses a connection without TLS, so every workload connects with the certificate authority in `deploy/authorities`.

Every service keeps a pool of connections open and polls its outbox, its deadlines and the ledger, so the instance never pauses while the workloads run. Scale the workloads to zero, or destroy the cluster, for the capacity to cost nothing. The storage and the backups cost money while the cluster exists, paused or not.

## The secrets

`modules/secrets` creates what External Secrets Operator needs to fill the Secrets of the cluster from AWS Secrets Manager, decision [0040](../../docs/decisions/archive/0001-0050/0040-external-secrets-operator-fills-the-secrets-of-a-cluster-on-aws-from-secrets-manager.md):

- one secret for each name in `stored`, named `<name>/<environment>`, such as `jaypay-dev/dev`, encrypted with a KMS key of the module that the role below may only decrypt with. The module creates the secret without a value. Its value is one JSON object with a key for each secret value of the environment, and it reaches Secrets Manager from the machine of the operator, see [Secrets from AWS Secrets Manager](../../deploy/README.md#secrets-from-aws-secrets-manager), so no value is in the configuration or in the state
- the role `<name>-secrets`, which may read those secrets and the ones in `readable`, such as the password of the database administrator, and nothing else. It cannot write a secret
- a pod identity association that gives the role to the service account `external-secrets` in the namespace `external-secrets` of the cluster in `cluster`, and to no other pod
- `kept_after_destroy`, true unless the environment says otherwise, keeps a destroyed secret for 30 days. The environment of a trial sets it to false, because a secret in its recovery window holds its name and the next `terraform apply` fails on it

## The sites

`modules/sites` puts the three sites of one environment on a domain over HTTPS, decision [0041](../../docs/decisions/archive/0001-0050/0041-terraform-owns-the-load-balancer-and-the-dns-records-of-the-sites.md):

- `zone` is a public hosted zone of Route 53 that exists, such as a subdomain that its parent delegates. The module looks it up and never creates or deletes it, because a new zone has other name servers and the delegation would have to be made again
- one certificate of AWS Certificate Manager that names `<host>.<zone>` of every site in `sites`, validated through records in the zone. AWS renews it, and its key never leaves AWS
- one Application Load Balancer in the given public subnets. It ends TLS 1.2 and newer on 443, answers 404 to a host that is no site, and sends port 80 to HTTPS
- `allowed` lists the address blocks that reach the load balancer. The environment of a trial names the address of its operator, and `0.0.0.0/0` opens the sites to everyone
- each host goes to the node port of its site on the nodes in `nodes.autoscaling_group`, and the security group of the nodes accepts those ports only from the load balancer. The gateway of the environment publishes its listeners on the same ports, see [A domain and HTTPS](../../deploy/README.md#a-domain-and-https)
- an alias record for each host

Nothing in the cluster creates a load balancer or a record, so `terraform destroy` removes all of it and the cluster holds no right to change them. The output `addresses` is the address of each site.

## Terraform from GitHub Actions

`modules/ci-roles` lets the workflows of the Terraform repository plan and apply one environment, decision [0038](../../docs/decisions/archive/0001-0050/0038-github-actions-applies-terraform-with-short-lived-credentials-after-an-approval.md). GitHub Actions gets credentials for one job through OpenID Connect, and no key is stored in GitHub.

- `<name>-plan` is assumed by a pull request and by the branch in `branch`, `main`. It has `ReadOnlyAccess`, reads the state and cannot write it, so its plans run with `-lock=false`.
- `<name>-apply` is assumed only by a job that runs in the GitHub environment in `environment`, which the Terraform repository limits to the main branch. It has the policies in `apply_policies` and the policy of its state from `modules/state-bucket`.
- `repository` is the start of the subject of every job of the repository, `repo:<owner>@<owner id>/<name>@<repository id>` for a repository created after 2026-07-15, as `gh api repos/<owner>/<name>/actions/oidc/customization/sub` shows it. The trust of a role names whole subjects and no pattern, and the module refuses a wildcard.
- An account has one provider for `token.actions.githubusercontent.com`. A second environment in the same account sets `provider_exists = true`.

The workflows follow three rules. A pull request shows the plan of each environment it changes. A merge into the main branch plans again, saves that plan, and stops. A person reads the plan and starts the run that applies the saved plan of that run, which Terraform refuses when the state changed in between. One run at a time changes an environment.

The run by hand stands where the approval of a reviewer of the GitHub environment would be. GitHub offers required reviewers for the environment of a private repository only from a larger plan than the one of this account.

`ReadOnlyAccess` lets a pull request read every object of the state bucket policy it was given and the settings of the account, which is why the Terraform repository is private and takes pull requests only from its owner.

## A first run and its end

Only after the owner confirmed the AWS profile and the budget, in the directory of the environment:

1. `terraform plan -out=plan.tfplan`, read what it creates, then `terraform apply plan.tfplan`. The cluster takes about a quarter of an hour.
2. `aws eks update-kubeconfig --name <name> --region ap-northeast-1`, and reach the stack with `kubectl port-forward`, or at the addresses of `modules/sites` when the environment has them.
3. Before the end, delete the namespaces of the stack and wait until their volumes are gone. A volume or a load balancer that Kubernetes created is unknown to Terraform, stays after `destroy`, costs money, and a load balancer keeps the network from being deleted.
4. `terraform destroy`.

While it runs, the environment costs by the hour for the control plane of the cluster, for each node with its disk, for each NAT gateway with its address and for the capacity of the database while it is not paused, and by the amount for the traffic through the NAT gateways, for the logs of the control plane and the flow log of the network, and for the storage and the secret of the database. Each of the four KMS keys costs a monthly fee while it exists.

`terraform destroy` removes everything the modules created, and that includes what a console does not show next to the cluster:

- the log group of the control plane, `/aws/eks/<name>/cluster`, and the flow log of the network with its log group, `/aws/vpc/<name>/flow`, and its role, `<name>-flow-log`
- Performance Insights, which goes with the instance of the database
- the backups of the database, when the environment sets `kept_after_destroy` to false

After `destroy` the state bucket is left, and four KMS keys for the 7 days in which a deletion can be cancelled, at no fee: the one of the Kubernetes secrets, the one of the storage of the database, and the ones of the two log groups. Check with `aws kms list-keys` and `aws logs describe-log-groups` that nothing else is. The cluster can write a last line after its log group is gone, which creates the group again without a key and without an end: delete it by hand then.

## First setup

In the Terraform repository, with credentials of the account, and only after the owner confirmed the AWS profile:

1. Copy `examples/bootstrap` as `bootstrap/`, set the bucket name and the environments, and point each `source` at the module of a release, decision [0047](../../docs/decisions/archive/0001-0050/0047-the-terraform-repository-reads-the-modules-by-version.md):

   ```hcl
   source = "git::https://github.com/chrysaor/jaypay-rs.git//infra/terraform/modules/state-bucket?ref=vX.Y.Z"
   ```

2. Run `terraform init` and `terraform apply` in `bootstrap/`. Its state is a local file at this point, because the bucket does not exist before the apply.
3. Add the backend to the `terraform` block of `bootstrap/`, then run `terraform init -migrate-state` and delete the local `terraform.tfstate`:

   ```hcl
   backend "s3" {
     bucket       = "<state-bucket>"
     key          = "jaypay/bootstrap/terraform.tfstate"
     region       = "ap-northeast-1"
     use_lockfile = true
   }
   ```

4. Copy `examples/environment` as the directory of the environment, set the bucket and the key of the environment in its backend, and run `terraform init`.

## Daily use

- Change an environment through a pull request in the Terraform repository, and run `terraform plan` and `terraform apply` in its directory.
- To take a module change into an environment, change the `ref` of its `source` in the Terraform repository and open a pull request. The plan on it shows what the new version changes.
- To add an environment, add its name to `environments` in `bootstrap/`, apply, and attach the new policy.
- To restore an earlier state, restore the earlier version of the object in the bucket.
