# The first real plan refused the roles of GitHub Actions

## What happened

[#175](https://github.com/chrysaor/jaypay-rs/pull/175) added `infra/terraform/modules/ci-roles`. The first plan of it against an AWS account, in the root module that creates the state bucket and the roles in one apply, stopped with `Error: Invalid for_each argument`: `var.state_policy is a string, known only after apply`. Nothing was created.

## Cause

The module attached the policies of the role that applies with one `for_each` over `concat(var.apply_policies, [var.state_policy])`. Terraform takes the keys of a `for_each` at plan. `state_policy` is the ARN of a policy that the `state-bucket` module creates in the same apply, so the key did not exist yet.

## Fix

The policy of the state has its own resource, `aws_iam_role_policy_attachment.apply_writes_the_state`, whose address the configuration sets. The `for_each` holds only `apply_policies`, which a caller writes as literals.

## Why the checks missed it

Every test passed `state_policy` as a literal ARN, which is known at plan. The module was never planned the way its only caller uses it, with the output of another module. `make verify` validates and tests each module alone and plans nothing against an account.

## What changed so it is caught next time

The test `a_state_policy_made_in_the_same_apply_can_be_planned` plans the module from `tests/state_policy_made_in_the_same_apply`, which passes a value that is unknown at plan. It fails with the same error on the old module.
