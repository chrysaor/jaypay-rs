mock_provider "aws" {
  mock_data "aws_iam_policy_document" {
    defaults = {
      json = "{\"Version\":\"2012-10-17\",\"Statement\":[]}"
    }
  }
}

variables {
  name    = "jaypay-dev"
  cluster = "jaypay-dev"
  stored  = ["platform", "staging"]
}

run "each_environment_has_one_secret_named_after_it" {
  command = plan

  assert {
    condition     = { for key, secret in aws_secretsmanager_secret.stored : key => secret.name } == { platform = "jaypay-dev/platform", staging = "jaypay-dev/staging" }
    error_message = "the secrets are not one per environment under the name of the cluster"
  }

  assert {
    condition     = output.stored == { platform = "jaypay-dev/platform", staging = "jaypay-dev/staging" }
    error_message = "the output does not name the secret of each environment"
  }
}

run "a_kept_secret_waits_30_days_before_it_is_gone" {
  command = plan

  assert {
    condition     = aws_secretsmanager_secret.stored["staging"].recovery_window_in_days == 30
    error_message = "a kept secret is deleted without a recovery window"
  }
}

run "a_secret_that_is_not_kept_frees_its_name_at_once" {
  command = plan

  variables {
    kept_after_destroy = false
  }

  assert {
    condition     = aws_secretsmanager_secret.stored["staging"].recovery_window_in_days == 0
    error_message = "a secret that is not kept holds its name after the destroy, so the next apply fails"
  }
}

run "the_operator_reads_only_these_secrets_and_cannot_write" {
  command = plan

  variables {
    readable = { database = "arn:aws:secretsmanager:ap-northeast-1:111122223333:secret:rds!cluster-example" }
  }

  assert {
    condition     = toset(local.read_actions) == toset(["secretsmanager:GetSecretValue", "secretsmanager:DescribeSecret"])
    error_message = "the operator may do more than read a secret"
  }

  assert {
    condition     = length(local.readable) == 3 && contains(local.readable, "arn:aws:secretsmanager:ap-northeast-1:111122223333:secret:rds!cluster-example")
    error_message = "the operator reads something else than the stored secrets and the named ones"
  }
}

run "only_the_service_account_of_the_operator_takes_the_role" {
  command = plan

  assert {
    condition     = aws_eks_pod_identity_association.operator.cluster_name == "jaypay-dev" && aws_eks_pod_identity_association.operator.namespace == "external-secrets" && aws_eks_pod_identity_association.operator.service_account == "external-secrets"
    error_message = "the role is tied to another service account than external-secrets/external-secrets"
  }
}
