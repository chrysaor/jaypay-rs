# Terraform

```
infra/terraform/
  envs/      one root module per environment, each with its own state
```

`envs/dev` configures the AWS provider for the development account and holds no resource. The DynamoDB table that money-query-service of the Java version used is gone with it, because the Rust version keeps the region totals in PostgreSQL, see decision [0015](../../docs/decisions/0015-the-stack-runs-every-service-from-the-rust-images.md).

## Checks without credentials

`make verify STEPS=terraform` runs `fmt -check`, `init -backend=false`, `validate` and `test` from the official image. CI runs the same step.

## State

An environment that stays up, or one that a GitOps controller or CI applies, needs shared state. Create a versioned S3 bucket and add this to the `terraform` block of the environment, then run `terraform init -migrate-state`:

```hcl
backend "s3" {
  bucket       = "<state-bucket>"
  key          = "jaypay/dev/terraform.tfstate"
  region       = "ap-northeast-2"
  use_lockfile = true
}
```

`use_lockfile` locks with an object next to the state. It requires Terraform 1.10, which `required_version` already demands.
