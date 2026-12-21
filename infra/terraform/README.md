# Terraform

```
infra/terraform/
  modules/
    state-bucket/   the S3 bucket that holds the Terraform state of every environment
    network/        a VPC over two availability zones with public and private subnets and a NAT gateway in each zone
    cluster/        an EKS cluster with one managed node group
    database/       an Aurora PostgreSQL Serverless v2 cluster that pauses without a connection
    secrets/        the secrets of the environments in Secrets Manager, and the role with which External Secrets Operator reads them
    sites/          a certificate, a load balancer and the DNS records that put the sites on a domain over HTTPS
    ci-roles/       the roles with which GitHub Actions plans and applies an environment, without a stored key
  examples/
    bootstrap/      a root module that creates the state bucket
    environment/    a root module of one environment, with its state in that bucket
  terraform-docs.yml  how terraform-docs writes the table of inputs and outputs of a module
  AGENTS.md         the rules for an agent that changes a module
```

This repository holds modules and examples only. They name no account, and the bucket name in them is a placeholder. The root module of each environment, its backend and its values live in the private Terraform repository, chrysaor/jaypay-rs-infra, which holds a copy of the modules here in its `modules/` and records the commit the copy came from, see decisions [0027](../../docs/decisions/archive/0.12.0/0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md) and [0042](../../docs/decisions/archive/0.14.0/0042-a-terraform-repository-holds-the-environments-and-a-copy-of-the-modules.md).

`examples/environment` configures the AWS provider and the backend and creates the network, the cluster, the database, the secrets and the sites. The examples name the region Tokyo, `ap-northeast-1`.

## Checks without credentials

`make verify STEPS=terraform` runs `fmt -check` on the whole directory and `init -backend=false`, `validate` and `test` on every module and every example, from the official image. The tests of a module run against a mocked provider. CI runs the same step.

The step also fails when a variable or an output of a module has no `description`, and when the table of inputs and outputs in the `README.md` of a module differs from what `terraform-docs` writes from the code. `make terraform-docs` writes the tables again, between the marks `BEGIN_TF_DOCS` and `END_TF_DOCS`. Change a description in `variables.tf` or `outputs.tf`, never in the table. See decision [0103](../../docs/decisions/archive/0.16.0/0103-terraform-docs-writes-the-inputs-and-outputs-of-each-module.md).

## The modules

Each module has a `README.md`: what it creates, what it does not create, an example, and its inputs and outputs.

| Module | What it creates | What it takes from another module |
| --- | --- | --- |
| [state-bucket](modules/state-bucket/README.md) | The S3 bucket of the state of every environment, and an IAM policy for each state | Nothing |
| [network](modules/network/README.md) | The VPC, its subnets and a NAT gateway in each zone | Nothing. It is given the name of the cluster, not an output of it |
| [cluster](modules/cluster/README.md) | The EKS cluster and its node group | The private subnets of `network` |
| [database](modules/database/README.md) | The Aurora PostgreSQL Serverless v2 cluster | The VPC and the private subnets of `network`, the security group of `cluster` |
| [secrets](modules/secrets/README.md) | The secrets of the environments and the role that reads them | The name of `cluster`, the administrator secret of `database` |
| [sites](modules/sites/README.md) | The certificate, the load balancer and the DNS records of the sites | The VPC and the public subnets of `network`, the security group and the Auto Scaling group of the nodes of `cluster` |
| [ci-roles](modules/ci-roles/README.md) | The roles with which GitHub Actions plans and applies | The bucket, the state key, the KMS key and the policy of `state-bucket` |

`examples/environment` wires `network`, `cluster`, `database`, `secrets` and `sites` this way, and `examples/bootstrap` creates the bucket. No example uses `ci-roles`. An agent reads [AGENTS.md](AGENTS.md) before it changes a module.


## A first run and its end

Only after the owner confirmed the AWS profile and the budget, in the directory of the environment:

1. `terraform plan -out=plan.tfplan`, read what it creates, then `terraform apply plan.tfplan`. The cluster takes about a quarter of an hour.
2. `aws eks update-kubeconfig --name <name> --region ap-northeast-1`, and reach the stack with `kubectl port-forward`, or at the addresses of [sites](modules/sites/README.md) when the environment has them.
3. Before the end, delete the namespaces of the stack and wait until their volumes are gone. A volume or a load balancer that Kubernetes created is unknown to Terraform, stays after `destroy`, costs money, and a load balancer keeps the network from being deleted.
4. `terraform destroy`.

While it runs, the environment costs by the hour for the control plane of the cluster, for each node with its disk, for each NAT gateway with its address and for the capacity of the database while it is not paused, and by the amount for the traffic through the NAT gateways, for the logs of the control plane and the flow log of the network, and for the storage and the secret of the database. Each of the five KMS keys costs a monthly fee while it exists.

`terraform destroy` removes everything the modules created, and that includes what a console does not show next to the cluster:

- the log group of the control plane, `/aws/eks/<name>/cluster`, and the flow log of the network with its log group, `/aws/vpc/<name>/flow`, and its role, `<name>-flow-log`
- Performance Insights, which goes with the instance of the database
- the backups of the database, when the environment sets `kept_after_destroy` to false

After `destroy` the state bucket is left, and five KMS keys for the 7 days in which a deletion can be cancelled, at no fee: the one of the Kubernetes secrets, the one of the storage of the database, the one of the stored secrets, and the ones of the two log groups. Check with `aws kms list-keys` and `aws logs describe-log-groups` that nothing else is. The cluster can write a last line after its log group is gone, which creates the group again without a key and without an end: delete it by hand then.

## First setup

In the Terraform repository, with credentials of the account, and only after the owner confirmed the AWS profile:

1. Copy `examples/bootstrap` as `bootstrap/`, set the bucket name and the environments, and point each `source` at the module of a release, decision [0047](../../docs/decisions/archive/0.14.0/0047-the-terraform-repository-reads-the-modules-by-version.md):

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
