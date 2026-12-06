mock_provider "aws" {
  mock_data "aws_iam_policy_document" {
    defaults = {
      json = "{\"Version\":\"2012-10-17\",\"Statement\":[]}"
    }
  }
}

override_resource {
  target          = aws_kms_key.stored
  override_during = plan
  values = {
    arn = "arn:aws:kms:ap-northeast-1:111122223333:key/stored"
  }
}

variables {
  name    = "jaypay-dev"
  cluster = "jaypay-dev"
  stored  = ["platform", "dev"]
}

run "each_environment_has_one_secret_named_after_it" {
  command = plan

  assert {
    condition     = { for key, secret in aws_secretsmanager_secret.stored : key => secret.name } == { platform = "jaypay-dev/platform", dev = "jaypay-dev/dev" }
    error_message = "the secrets are not one per environment under the name of the cluster"
  }

  assert {
    condition     = output.stored == { platform = "jaypay-dev/platform", dev = "jaypay-dev/dev" }
    error_message = "the output does not name the secret of each environment"
  }
}

run "a_kept_secret_waits_30_days_before_it_is_gone" {
  command = plan

  assert {
    condition     = aws_secretsmanager_secret.stored["dev"].recovery_window_in_days == 30
    error_message = "a kept secret is deleted without a recovery window"
  }
}

run "a_secret_that_is_not_kept_frees_its_name_at_once" {
  command = plan

  variables {
    kept_after_destroy = false
  }

  assert {
    condition     = aws_secretsmanager_secret.stored["dev"].recovery_window_in_days == 0
    error_message = "a secret that is not kept holds its name after the destroy, so the next apply fails"
  }
}

run "the_secrets_are_encrypted_with_a_key_of_the_module_that_the_operator_may_only_decrypt_with" {
  command = plan

  assert {
    condition     = alltrue([for secret in aws_secretsmanager_secret.stored : secret.kms_key_id == aws_kms_key.stored.arn])
    error_message = "a secret is not encrypted with the key of the module"
  }

  assert {
    condition     = aws_kms_key.stored.enable_key_rotation
    error_message = "the key of the secrets does not rotate"
  }

  assert {
    condition     = data.aws_iam_policy_document.read.statement[1].actions == toset(["kms:Decrypt"]) && data.aws_iam_policy_document.read.statement[1].resources == toset([aws_kms_key.stored.arn])
    error_message = "the operator may do more or less with the key than decrypt"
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
