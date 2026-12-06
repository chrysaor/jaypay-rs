mock_provider "aws" {
  mock_data "aws_iam_policy_document" {
    defaults = {
      json = "{\"Version\":\"2012-10-17\",\"Statement\":[]}"
    }
  }

  mock_data "aws_caller_identity" {
    defaults = {
      account_id = "000000000000"
    }
  }

  mock_data "aws_region" {
    defaults = {
      region = "ap-northeast-1"
    }
  }

  mock_data "aws_partition" {
    defaults = {
      partition = "aws"
    }
  }
}

override_resource {
  target          = aws_kms_key.secrets
  override_during = plan
  values = {
    arn = "arn:aws:kms:ap-northeast-1:000000000000:key/example"
  }
}

variables {
  name               = "jaypay-dev"
  kubernetes_version = "1.36"
  subnets            = ["subnet-a", "subnet-c"]
  api_access         = ["203.0.113.7/32"]
  administrators     = ["arn:aws:iam::000000000000:role/operator"]
  nodes = {
    instance_types = ["t4g.large"]
    ami_type       = "AL2023_ARM_64_STANDARD"
    count          = 2
  }
}

run "the_api_is_reachable_only_from_the_named_addresses_and_from_inside_the_network" {
  command = plan

  assert {
    condition     = aws_eks_cluster.this.vpc_config[0].public_access_cidrs == toset(["203.0.113.7/32"])
    error_message = "the API of the cluster is open to other addresses than the named ones"
  }

  assert {
    condition     = aws_eks_cluster.this.vpc_config[0].endpoint_private_access
    error_message = "the nodes cannot reach the API inside the network"
  }
}

run "the_whole_internet_is_refused_as_an_address_block_of_the_api" {
  command = plan

  variables {
    api_access = ["0.0.0.0/0"]
  }

  expect_failures = [var.api_access]
}

run "access_is_given_through_access_entries_and_the_secrets_are_encrypted_with_a_key_of_the_cluster" {
  command = plan

  assert {
    condition     = aws_eks_cluster.this.access_config[0].authentication_mode == "API"
    error_message = "the cluster still reads the aws-auth ConfigMap"
  }

  assert {
    condition     = one(aws_eks_cluster.this.encryption_config).resources == toset(["secrets"]) && one(one(aws_eks_cluster.this.encryption_config).provider).key_arn == "arn:aws:kms:ap-northeast-1:000000000000:key/example"
    error_message = "the secrets of the cluster are not encrypted with the key of the module"
  }

  assert {
    condition     = aws_kms_key.secrets.enable_key_rotation
    error_message = "the key does not rotate"
  }

  assert {
    condition     = keys(aws_eks_access_policy_association.administrator) == ["arn:aws:iam::000000000000:role/operator"]
    error_message = "the named administrator has no access entry"
  }
}

run "the_cluster_writes_every_log_of_its_control_plane" {
  command = plan

  assert {
    condition     = aws_eks_cluster.this.enabled_cluster_log_types == toset(["api", "audit", "authenticator", "controllerManager", "scheduler"])
    error_message = "the cluster does not write the five logs of its control plane"
  }
}

run "the_log_group_of_the_cluster_belongs_to_the_module_so_that_destroy_removes_it" {
  command = plan

  assert {
    condition     = aws_cloudwatch_log_group.cluster.name == "/aws/eks/jaypay-dev/cluster" && aws_cloudwatch_log_group.cluster.retention_in_days == 7
    error_message = "the logs of the cluster go to a group the module does not own, or are kept without an end"
  }

  assert {
    condition     = aws_kms_key.secrets.deletion_window_in_days == 7
    error_message = "the key of a destroyed cluster stays for longer than a week"
  }
}

run "the_node_group_keeps_the_given_number_of_nodes_in_the_given_subnets" {
  command = plan

  assert {
    condition     = aws_eks_node_group.this.scaling_config[0].desired_size == 2 && aws_eks_node_group.this.scaling_config[0].min_size == 2 && aws_eks_node_group.this.scaling_config[0].max_size == 2
    error_message = "the node group does not keep the given number of nodes"
  }

  assert {
    condition     = aws_eks_node_group.this.subnet_ids == toset(["subnet-a", "subnet-c"]) && aws_eks_node_group.this.instance_types == tolist(["t4g.large"])
    error_message = "the nodes are not of the given type in the given subnets"
  }
}

run "the_nodes_only_pull_images_and_the_volume_driver_gets_its_rights_through_pod_identity" {
  command = plan

  assert {
    condition     = toset(keys(aws_iam_role_policy_attachment.node)) == toset(["AmazonEKSWorkerNodePolicy", "AmazonEKS_CNI_Policy", "AmazonEC2ContainerRegistryPullOnly"])
    error_message = "the role of the nodes carries other policies than the three it needs"
  }

  assert {
    condition     = one(aws_eks_addon.volumes.pod_identity_association).service_account == "ebs-csi-controller-sa"
    error_message = "the volume driver does not get its role through pod identity"
  }

  assert {
    condition     = toset(keys(aws_eks_addon.this)) == toset(["vpc-cni", "kube-proxy", "coredns", "eks-pod-identity-agent"])
    error_message = "an add-on of the cluster is missing"
  }
}

run "the_network_plugin_enforces_network_policies" {
  command = plan

  assert {
    condition     = jsondecode(aws_eks_addon.this["vpc-cni"].configuration_values).enableNetworkPolicy == "true"
    error_message = "the vpc-cni add-on has to enforce NetworkPolicy, which it does not by default"
  }
}

run "the_log_group_of_the_cluster_is_encrypted_with_a_key_that_only_cloudwatch_logs_uses_for_that_group" {
  command = plan

  assert {
    condition     = aws_kms_key.logs.enable_key_rotation && aws_kms_key.logs.deletion_window_in_days == 7
    error_message = "the key of the logs does not rotate, or outlives a destroy by more than 7 days"
  }

  assert {
    condition     = [for statement in jsondecode(aws_kms_key.logs.policy).Statement : statement.Condition.ArnEquals["kms:EncryptionContext:aws:logs:arn"] if try(statement.Principal.Service, "") == "logs.ap-northeast-1.amazonaws.com"] == ["arn:aws:logs:ap-northeast-1:000000000000:log-group:/aws/eks/jaypay-dev/cluster"]
    error_message = "CloudWatch Logs may not use the key, or may use it for another log group"
  }

  assert {
    condition     = [for statement in jsondecode(aws_kms_key.logs.policy).Statement : statement.Action if try(statement.Principal.AWS, "") == "arn:aws:iam::000000000000:root"] == ["kms:*"]
    error_message = "the account does not administer the key"
  }
}
