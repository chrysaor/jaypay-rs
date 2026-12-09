# ci-roles

The roles with which GitHub Actions plans and applies one environment, without a stored key.

## What it creates

The module lets the workflows of the Terraform repository plan and apply one environment, decision [0038](../../../../docs/decisions/archive/0001-0050/0038-github-actions-applies-terraform-with-short-lived-credentials-after-an-approval.md). GitHub Actions gets credentials for one job through OpenID Connect, and no key is stored in GitHub.

- `<name>-plan` is assumed by a pull request and by the branch in `branch`, `main`. It has `ReadOnlyAccess`, reads the state and cannot write it, so its plans run with `-lock=false`.
- `<name>-apply` is assumed only by a job that runs in the GitHub environment in `environment`, which the Terraform repository limits to the main branch. It has the policies in `apply_policies` and the policy of its state from [state-bucket](../state-bucket/README.md).
- `repository` is the start of the subject of every job of the repository, `repo:<owner>@<owner id>/<name>@<repository id>` for a repository created after 2026-07-15, as `gh api repos/<owner>/<name>/actions/oidc/customization/sub` shows it. The trust of a role names whole subjects and no pattern, and the module refuses a wildcard.
- An account has one provider for `token.actions.githubusercontent.com`. A second environment in the same account sets `provider_exists = true`.

## What it does not create

- It creates no workflow and no GitHub environment. Those live in the Terraform repository.
- It creates no policy of the state. It takes the ARN of the one that [state-bucket](../state-bucket/README.md) creates.
- It stores no key, in GitHub or anywhere else.

## How the workflows use the roles

The workflows follow three rules. A pull request shows the plan of each environment it changes. A merge into the main branch plans again, saves that plan, and stops. A person reads the plan and starts the run that applies the saved plan of that run, which Terraform refuses when the state changed in between. One run at a time changes an environment.

The run by hand stands where the approval of a reviewer of the GitHub environment would be. GitHub offers required reviewers for the environment of a private repository only from a larger plan than the one of this account.

`ReadOnlyAccess` lets a pull request read every object of the state bucket policy it was given and the settings of the account, which is why the Terraform repository is private and takes pull requests only from its owner.

## Example

No example under `examples/` uses the module. In a root module that also creates the state bucket as `module.state`, with a placeholder for the repository and the policy that the tests of the module name:

```hcl
module "roles" {
  source = "../../modules/ci-roles"

  name        = "jaypay-dev"
  repository  = "repo:example@1/environments@2"
  environment = "dev"

  state = {
    bucket = module.state.bucket
    object = module.state.keys["dev"]
    key    = module.state.key
  }

  state_policy   = module.state.policies["dev"]
  apply_policies = ["arn:aws:iam::aws:policy/AdministratorAccess"]
}
```

<!-- BEGIN_TF_DOCS -->
## Inputs

| Name | Description | Type | Default | Required |
| ---- | ----------- | ---- | ------- | :------: |
| name | The start of the names of the roles, `<name>-plan` and `<name>-apply`. | `string` | n/a | yes |
| repository | The start of the subject of every job of the repository, such as `repo:owner@1/name@2`, without a wildcard. | `string` | n/a | yes |
| environment | The name of the GitHub environment whose jobs assume the role that applies. | `string` | n/a | yes |
| branch | The branch whose jobs assume the role that plans, as the jobs of a pull request do. | `string` | `"main"` | no |
| provider\_exists | Whether the account already has the OpenID Connect provider of GitHub Actions. With false, the module creates it. | `bool` | `false` | no |
| state | The bucket, the key of the object and the ARN of the KMS key of the state that the role that plans reads. | <pre>object({<br/>    bucket = string<br/>    object = string<br/>    key    = string<br/>  })</pre> | n/a | yes |
| state\_policy | The ARN of the policy of the state from `state-bucket`, which the role that applies gets. | `string` | n/a | yes |
| plan\_policies | The ARNs of the policies of the role that plans. | `list(string)` | <pre>[<br/>  "arn:aws:iam::aws:policy/ReadOnlyAccess"<br/>]</pre> | no |
| apply\_policies | The ARNs of the policies of the role that applies, at least one. | `list(string)` | n/a | yes |

## Outputs

| Name | Description |
| ---- | ----------- |
| plan\_role | The ARN of the role that plans. |
| apply\_role | The ARN of the role that applies. |
<!-- END_TF_DOCS -->
