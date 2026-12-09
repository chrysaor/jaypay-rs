mock_provider "aws" {}

override_resource {
  target          = aws_kms_key.storage
  override_during = plan
  values = {
    arn = "arn:aws:kms:ap-northeast-1:000000000000:key/example"
  }
}

variables {
  name           = "jaypay-dev"
  engine_version = "18.4"
  network        = "vpc-example"
  subnets        = ["subnet-a", "subnet-c"]
  clients        = { nodes = "sg-nodes" }
}

run "the_cluster_is_aurora_postgresql_serverless_v2_that_pauses_without_a_connection" {
  command = plan

  assert {
    condition     = aws_rds_cluster.this.engine == "aurora-postgresql" && aws_rds_cluster.this.engine_version == "18.4" && aws_rds_cluster.this.engine_mode == "provisioned"
    error_message = "the cluster is not Aurora PostgreSQL of the given version"
  }

  assert {
    condition     = aws_rds_cluster_instance.writer.instance_class == "db.serverless"
    error_message = "the instance is not serverless"
  }

  assert {
    condition     = one(aws_rds_cluster.this.serverlessv2_scaling_configuration).min_capacity == 0 && one(aws_rds_cluster.this.serverlessv2_scaling_configuration).max_capacity == 2 && one(aws_rds_cluster.this.serverlessv2_scaling_configuration).seconds_until_auto_pause == 300
    error_message = "the capacity does not go down to 0 ACU after 300 seconds, or goes above 2 ACU"
  }
}

run "a_cluster_that_never_pauses_has_no_pause_time" {
  command = plan

  variables {
    capacity = { min = 0.5, max = 4 }
  }

  assert {
    condition     = one(aws_rds_cluster.this.serverlessv2_scaling_configuration).min_capacity == 0.5 && local.pause_after_seconds == null
    error_message = "a cluster with a minimum above 0 ACU carries a pause time"
  }
}

run "only_the_named_clients_reach_the_database_and_it_has_no_public_address" {
  command = plan

  assert {
    condition     = keys(aws_vpc_security_group_ingress_rule.client) == ["nodes"] && aws_vpc_security_group_ingress_rule.client["nodes"].referenced_security_group_id == "sg-nodes"
    error_message = "the database is open to something else than the security group of its clients"
  }

  assert {
    condition     = aws_vpc_security_group_ingress_rule.client["nodes"].from_port == 5432 && aws_vpc_security_group_ingress_rule.client["nodes"].to_port == 5432 && aws_vpc_security_group_ingress_rule.client["nodes"].cidr_ipv4 == null
    error_message = "the rule opens another port than 5432, or an address block"
  }

  assert {
    condition     = aws_rds_cluster_instance.writer.publicly_accessible == false
    error_message = "the instance has a public address"
  }
}

run "aws_keeps_the_password_of_the_administrator_and_the_storage_is_encrypted_with_a_key_of_its_own" {
  command = plan

  assert {
    condition     = aws_rds_cluster.this.manage_master_user_password && aws_rds_cluster.this.master_password == null
    error_message = "the password of the administrator is in the configuration"
  }

  assert {
    condition     = aws_rds_cluster.this.storage_encrypted && aws_rds_cluster.this.kms_key_id == aws_kms_key.storage.arn
    error_message = "the storage is not encrypted with the key of the module"
  }

  assert {
    condition     = aws_kms_key.storage.enable_key_rotation && aws_kms_key.storage.deletion_window_in_days == 7
    error_message = "the key does not rotate, or outlives a destroy by more than 7 days"
  }
}

run "performance_insights_keeps_a_week_under_the_key_of_the_module" {
  command = plan

  assert {
    condition     = aws_rds_cluster_instance.writer.performance_insights_enabled && aws_rds_cluster_instance.writer.performance_insights_retention_period == 7
    error_message = "the instance does not keep Performance Insights for 7 days"
  }

  assert {
    condition     = aws_rds_cluster_instance.writer.performance_insights_kms_key_id == aws_kms_key.storage.arn
    error_message = "Performance Insights is not encrypted with the key of the module"
  }
}

run "the_cluster_runs_without_jit_in_a_parameter_group_of_its_major_version" {
  command = plan

  assert {
    condition     = aws_rds_cluster_parameter_group.this.family == "aurora-postgresql18"
    error_message = "the parameter group is not of the major version of the engine"
  }

  assert {
    condition     = [for parameter in aws_rds_cluster_parameter_group.this.parameter : parameter.value if parameter.name == "jit"] == ["0"]
    error_message = "the cluster compiles queries, and a backend that compiled one keeps its memory"
  }

  assert {
    condition     = aws_rds_cluster.this.db_cluster_parameter_group_name == "jaypay-dev"
    error_message = "the cluster does not use the parameter group of the module"
  }
}

run "the_backups_of_a_week_are_kept" {
  command = plan

  assert {
    condition     = aws_rds_cluster.this.backup_retention_period == 7
    error_message = "the cluster does not keep the backups of 7 days"
  }
}

run "a_cluster_is_kept_unless_the_environment_says_otherwise" {
  command = plan

  assert {
    condition     = aws_rds_cluster.this.deletion_protection && aws_rds_cluster.this.skip_final_snapshot == false && aws_rds_cluster.this.final_snapshot_identifier == "jaypay-dev-final"
    error_message = "a destroy removes the cluster without a question and without a last snapshot"
  }
}

run "a_cluster_of_a_trial_goes_with_destroy_and_leaves_no_snapshot" {
  command = plan

  variables {
    kept_after_destroy = false
  }

  assert {
    condition     = aws_rds_cluster.this.deletion_protection == false && aws_rds_cluster.this.skip_final_snapshot
    error_message = "the cluster of a trial survives destroy or leaves a snapshot"
  }
}

run "a_pause_time_below_five_minutes_is_refused" {
  command = plan

  variables {
    capacity = { pause_after_seconds = 60 }
  }

  expect_failures = [var.capacity]
}
