mock_provider "aws" {}

override_resource {
  target          = aws_kms_key.state
  override_during = plan
  values = {
    arn = "arn:aws:kms:ap-northeast-2:000000000000:key/example"
  }
}

variables {
  name         = "example-terraform-state"
  environments = ["dev", "staging"]
}

run "the_bucket_keeps_every_version_of_a_state" {
  command = plan

  assert {
    condition     = aws_s3_bucket.state.bucket == "example-terraform-state"
    error_message = "the bucket does not carry the given name"
  }

  assert {
    condition     = aws_s3_bucket_versioning.state.versioning_configuration[0].status == "Enabled"
    error_message = "versioning is not enabled"
  }
}

run "the_bucket_is_encrypted_and_closed_to_the_public" {
  command = plan

  assert {
    condition     = one(one(aws_s3_bucket_server_side_encryption_configuration.state.rule).apply_server_side_encryption_by_default).sse_algorithm == "aws:kms"
    error_message = "the bucket is not encrypted with a KMS key"
  }

  assert {
    condition     = one(one(aws_s3_bucket_server_side_encryption_configuration.state.rule).apply_server_side_encryption_by_default).kms_master_key_id == "arn:aws:kms:ap-northeast-2:000000000000:key/example"
    error_message = "the bucket is not encrypted with the key of the module"
  }

  assert {
    condition     = aws_kms_key.state.enable_key_rotation
    error_message = "the key does not rotate"
  }

  assert {
    condition = alltrue([
      aws_s3_bucket_public_access_block.state.block_public_acls,
      aws_s3_bucket_public_access_block.state.block_public_policy,
      aws_s3_bucket_public_access_block.state.ignore_public_acls,
      aws_s3_bucket_public_access_block.state.restrict_public_buckets,
    ])
    error_message = "public access is not blocked in all four ways"
  }
}

run "the_bucket_denies_a_request_without_tls" {
  command = plan

  assert {
    condition = anytrue([
      for statement in jsondecode(aws_s3_bucket_policy.state.policy).Statement :
      statement.Effect == "Deny" && statement.Condition.Bool["aws:SecureTransport"] == "false"
    ])
    error_message = "the bucket policy does not deny a request without TLS"
  }
}

run "each_environment_has_its_own_key_and_a_policy_for_it_alone" {
  command = plan

  assert {
    condition     = output.keys == { dev = "jaypay/dev/terraform.tfstate", staging = "jaypay/staging/terraform.tfstate" }
    error_message = "the keys are not one per environment"
  }

  assert {
    condition = alltrue([
      for resource in flatten([
        for statement in jsondecode(aws_iam_policy.environment["dev"].policy).Statement : statement.Resource
      ]) : !strcontains(resource, "staging")
    ])
    error_message = "the policy of dev names the state of staging"
  }

  assert {
    condition = contains(flatten([
      for statement in jsondecode(aws_iam_policy.environment["dev"].policy).Statement : statement.Resource
    ]), "arn:aws:s3:::example-terraform-state/jaypay/dev/terraform.tfstate.tflock")
    error_message = "the policy of dev does not cover the lock object"
  }

  assert {
    condition = anytrue([
      for statement in jsondecode(aws_iam_policy.environment["dev"].policy).Statement :
      contains(flatten([statement.Action]), "kms:GenerateDataKey") && contains(flatten([statement.Resource]), "arn:aws:kms:ap-northeast-2:000000000000:key/example")
    ])
    error_message = "the policy of dev does not allow the use of the key"
  }
}

run "an_environment_name_that_is_not_a_path_segment_is_refused" {
  command = plan

  variables {
    environments = ["dev/../staging"]
  }

  expect_failures = [var.environments]
}
