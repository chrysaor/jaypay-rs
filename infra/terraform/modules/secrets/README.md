# secrets

The secrets of the environments in Secrets Manager, and the role with which External Secrets Operator reads them.

## What it creates

What External Secrets Operator needs to fill the Secrets of the cluster from AWS Secrets Manager, decision [0040](../../../../docs/decisions/archive/0001-0050/0040-external-secrets-operator-fills-the-secrets-of-a-cluster-on-aws-from-secrets-manager.md):

- one secret for each name in `stored`, named `<name>/<environment>`, such as `jaypay-dev/dev`, encrypted with a KMS key of the module that the role below may only decrypt with
- the role `<name>-secrets`, which may read those secrets and the ones in `readable`, such as the password of the database administrator, and nothing else. It cannot write a secret
- a pod identity association that gives the role to the service account `external-secrets` in the namespace `external-secrets` of the cluster in `cluster`, and to no other pod
- `kept_after_destroy`, true unless the environment says otherwise, keeps a destroyed secret for 30 days. The environment of a trial sets it to false, because a secret in its recovery window holds its name and the next `terraform apply` fails on it

## What it does not create

- The module creates the secret without a value. Its value is one JSON object with a key for each secret value of the environment, and it reaches Secrets Manager from the machine of the operator, see [Secrets from AWS Secrets Manager](../../../../deploy/README.md#secrets-from-aws-secrets-manager), so no value is in the configuration or in the state.
- It does not install External Secrets Operator. It only gives its service account the role.
- It creates no secret of `readable`. Those exist elsewhere, and the role only reads them.

## Example

From [examples/environment](../../examples/environment/main.tf), which is the environment of a trial:

```hcl
module "secrets" {
  source = "../../modules/secrets"

  name               = "jaypay-dev"
  cluster            = module.cluster.name
  stored             = ["platform", "dev"]
  readable           = { database = module.database.administrator_secret }
  kept_after_destroy = false
}
```

<!-- BEGIN_TF_DOCS -->
## Inputs

| Name | Description | Type | Default | Required |
| ---- | ----------- | ---- | ------- | :------: |
| name | The start of the name of each secret, `<name>/<stored name>`, and of the role `<name>-secrets`. | `string` | n/a | yes |
| cluster | The name of the EKS cluster in which the service account of External Secrets Operator gets the role through pod identity. | `string` | n/a | yes |
| stored | The names for which the module creates a secret `<name>/<stored name>` without a value. | `set(string)` | n/a | yes |
| readable | The ARNs of secrets made elsewhere that the role may also read, such as the password of the database administrator. The module does not use the keys. | `map(string)` | `{}` | no |
| operator | The namespace and the service account of External Secrets Operator, which get the role. | <pre>object({<br/>    namespace       = optional(string, "external-secrets")<br/>    service_account = optional(string, "external-secrets")<br/>  })</pre> | `{}` | no |
| kept\_after\_destroy | Whether a destroyed secret is kept for 30 days. With false, it is gone at once and its name is free. | `bool` | `true` | no |

## Outputs

| Name | Description |
| ---- | ----------- |
| stored | The name of each secret in Secrets Manager, by its name in `stored`. |
| role | The ARN of the role with which External Secrets Operator reads the secrets. |
<!-- END_TF_DOCS -->
