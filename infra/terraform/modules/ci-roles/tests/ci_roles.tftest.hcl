mock_provider "aws" {
  mock_data "aws_caller_identity" {
    defaults = {
      account_id = "111122223333"
    }
  }

  mock_data "aws_partition" {
    defaults = {
      partition = "aws"
    }
  }
}

override_resource {
  target          = aws_iam_openid_connect_provider.github
  override_during = plan
  values = {
    arn = "arn:aws:iam::111122223333:oidc-provider/created-by-the-module"
  }
}

variables {
  name           = "jaypay-dev"
  repository     = "repo:example@1/environments@2"
  environment    = "dev"
  state          = { bucket = "example-state", object = "jaypay/dev/terraform.tfstate", key = "arn:aws:kms:ap-northeast-1:111122223333:key/example" }
  state_policy   = "arn:aws:iam::111122223333:policy/example-state-dev"
  apply_policies = ["arn:aws:iam::aws:policy/AdministratorAccess"]
}

run "only_a_job_of_the_environment_assumes_the_role_that_applies" {
  command = plan

  assert {
    condition     = jsondecode(aws_iam_role.apply.assume_role_policy).Statement[0].Condition.StringEquals["token.actions.githubusercontent.com:sub"] == ["repo:example@1/environments@2:environment:dev"]
    error_message = "the role that applies trusts another subject than the jobs of the environment dev"
  }

  assert {
    condition     = jsondecode(aws_iam_role.apply.assume_role_policy).Statement[0].Condition.StringEquals["token.actions.githubusercontent.com:aud"] == "sts.amazonaws.com"
    error_message = "the role that applies takes a token that was issued for another audience"
  }

  assert {
    condition     = length(jsondecode(aws_iam_role.apply.assume_role_policy).Statement) == 1 && keys(jsondecode(aws_iam_role.apply.assume_role_policy).Statement[0].Condition) == ["StringEquals"]
    error_message = "the trust of the role that applies has a second statement or a condition that matches a pattern"
  }
}

run "pull_requests_and_the_main_branch_assume_the_role_that_plans" {
  command = plan

  assert {
    condition     = jsondecode(aws_iam_role.plan.assume_role_policy).Statement[0].Condition.StringEquals["token.actions.githubusercontent.com:sub"] == ["repo:example@1/environments@2:pull_request", "repo:example@1/environments@2:ref:refs/heads/main"]
    error_message = "the role that plans trusts another subject than pull requests and the main branch"
  }
}

run "the_role_that_plans_reads_the_state_and_cannot_write_it" {
  command = plan

  assert {
    condition     = toset(flatten([for statement in jsondecode(aws_iam_role_policy.plan_reads_the_state.policy).Statement : statement.Action])) == toset(["s3:ListBucket", "s3:GetObject", "kms:Decrypt"])
    error_message = "the role that plans may do more to the state than read it"
  }

  assert {
    condition     = keys(aws_iam_role_policy_attachment.plan) == ["arn:aws:iam::aws:policy/ReadOnlyAccess"]
    error_message = "the role that plans has another policy than ReadOnlyAccess, or the policy that writes the state"
  }
}

run "the_role_that_applies_gets_the_named_policies_and_the_state" {
  command = plan

  assert {
    condition     = keys(aws_iam_role_policy_attachment.apply) == ["arn:aws:iam::aws:policy/AdministratorAccess"]
    error_message = "the role that applies lacks a named policy"
  }

  assert {
    condition     = aws_iam_role_policy_attachment.apply_writes_the_state.policy_arn == "arn:aws:iam::111122223333:policy/example-state-dev"
    error_message = "the role that applies lacks the policy of its state"
  }
}

run "an_account_that_has_the_provider_does_not_get_a_second_one" {
  command = plan

  variables {
    provider_exists = true
  }

  assert {
    condition     = length(aws_iam_openid_connect_provider.github) == 0
    error_message = "the module creates a provider in an account that has one"
  }

  assert {
    condition     = jsondecode(aws_iam_role.apply.assume_role_policy).Statement[0].Principal.Federated == "arn:aws:iam::111122223333:oidc-provider/token.actions.githubusercontent.com"
    error_message = "the roles do not trust the provider of the account"
  }
}

run "a_repository_with_a_wildcard_is_refused" {
  command = plan

  variables {
    repository = "repo:example@1/*"
  }

  expect_failures = [var.repository]
}

run "a_repository_that_carries_a_branch_is_refused" {
  command = plan

  variables {
    repository = "repo:example@1/environments@2:ref:refs/heads/main"
  }

  expect_failures = [var.repository]
}

run "a_role_that_applies_without_a_policy_is_refused" {
  command = plan

  variables {
    apply_policies = []
  }

  expect_failures = [var.apply_policies]
}

run "a_state_policy_made_in_the_same_apply_can_be_planned" {
  command = plan

  module {
    source = "./tests/state_policy_made_in_the_same_apply"
  }
}
