# Terraform

```
infra/terraform/
  modules/
    state-bucket/   the S3 bucket that holds the Terraform state of every environment
  examples/
    bootstrap/      a root module that creates the state bucket
    environment/    a root module of one environment, with its state in that bucket
```

This repository holds modules and examples only. They name no account, and the bucket name in them is a placeholder. The root module of each environment, its backend and its values live in the private environment repository, which names the modules here by the full commit of a release, see decision [0027](../../docs/decisions/0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md).

No module creates a resource of the application yet. `examples/environment` configures the AWS provider and the backend and holds no resource.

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

## First setup

In the environment repository, with credentials of the account, and only after the owner confirmed the AWS profile:

1. Copy `examples/bootstrap` as `bootstrap/`, set the bucket name and the environments, and point `source` at this repository:

   ```hcl
   source = "git::https://github.com/chrysaor/jaypay-rs.git//infra/terraform/modules/state-bucket?ref=<full commit>"
   ```

2. Run `terraform init` and `terraform apply` in `bootstrap/`. Its state is a local file at this point, because the bucket does not exist before the apply.
3. Add the backend to the `terraform` block of `bootstrap/`, then run `terraform init -migrate-state` and delete the local `terraform.tfstate`:

   ```hcl
   backend "s3" {
     bucket       = "<state-bucket>"
     key          = "jaypay/bootstrap/terraform.tfstate"
     region       = "ap-northeast-2"
     use_lockfile = true
   }
   ```

4. Copy `examples/environment` as the directory of the environment, set the bucket and the key of the environment in its backend, and run `terraform init`.

## Daily use

- Change an environment through a pull request in the environment repository, and run `terraform plan` and `terraform apply` in its directory.
- To take a module change into an environment, change the commit in `ref` to the commit of the release that holds it.
- To add an environment, add its name to `environments` in `bootstrap/`, apply, and attach the new policy.
- To restore an earlier state, restore the earlier version of the object in the bucket.
