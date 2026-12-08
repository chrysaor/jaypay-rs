# state-bucket

The S3 bucket that holds the Terraform state of every environment, and for each environment an IAM policy for its own state.

## What it creates

One bucket for the state of every environment:

- versioning, so an earlier state can be restored
- encryption with a KMS key of its own, which rotates every year
- public access blocked in all four ways
- a bucket policy that denies every request without TLS
- `prevent_destroy`, so `terraform destroy` fails for the bucket

Each environment has its own state under the key `jaypay/<environment>/terraform.tfstate`. The lock is the object `terraform.tfstate.tflock` next to it, written by `use_lockfile`, which needs Terraform 1.10.

For each environment the module also creates an IAM policy that allows listing, reading and writing that one state and its lock and the use of the key, and no state of another environment. Attach it to the person or the CI role that applies the environment. The output `policies` holds the ARNs.

## What it does not create

- There is no DynamoDB table. The lock is an object in the bucket.
- It attaches no policy. The root module, or [ci-roles](../ci-roles/README.md) through `state_policy`, gives a policy to who applies.
- It configures no backend. The root module that creates the bucket keeps its state in a local file until [First setup](../../README.md#first-setup) moves it into the bucket.

## Example

[examples/bootstrap](../../examples/bootstrap/main.tf) is a root module that creates the bucket. The bucket name in it is a placeholder.

```hcl
module "state" {
  source = "../../modules/state-bucket"

  name         = "example-terraform-state"
  environments = ["dev"]
}
```

To add an environment or to restore an earlier state, see [Daily use](../../README.md#daily-use).

<!-- BEGIN_TF_DOCS -->
## Inputs

| Name | Description | Type | Default | Required |
| ---- | ----------- | ---- | ------- | :------: |
| name | The name of the S3 bucket that holds the state. The alias of its KMS key and the name of each policy start with it. | `string` | n/a | yes |
| environments | The names of the environments. Each gets the state key `jaypay/<environment>/terraform.tfstate` and an IAM policy for that state alone. | `set(string)` | n/a | yes |

## Outputs

| Name | Description |
| ---- | ----------- |
| bucket | The name of the state bucket, for the backend of an environment. |
| keys | The key of the state object of each environment, by the name of the environment. |
| policies | The ARN of the IAM policy of each environment, by the name of the environment, to attach to the person or the role that applies it. |
| key | The ARN of the KMS key that encrypts the bucket, which `ci-roles` takes as `state.key`. |
<!-- END_TF_DOCS -->
