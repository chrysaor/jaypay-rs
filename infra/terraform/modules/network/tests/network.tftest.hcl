mock_provider "aws" {
  mock_data "aws_partition" {
    defaults = {
      partition = "aws"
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

  mock_resource "aws_kms_key" {
    defaults = {
      arn = "arn:aws:kms:ap-northeast-1:000000000000:key/00000000-0000-0000-0000-000000000000"
    }
  }

  mock_resource "aws_cloudwatch_log_group" {
    defaults = {
      arn = "arn:aws:logs:ap-northeast-1:000000000000:log-group:/aws/vpc/jaypay-dev/flow"
    }
  }

  mock_resource "aws_iam_role" {
    defaults = {
      arn = "arn:aws:iam::000000000000:role/jaypay-dev-flow-log"
    }
  }
}

variables {
  name    = "jaypay-dev"
  cluster = "jaypay-dev"
  zones   = ["ap-northeast-1a", "ap-northeast-1c"]
}

run "each_zone_gets_a_public_and_a_private_subnet_that_do_not_overlap" {
  command = plan

  assert {
    condition     = { for zone, subnet in aws_subnet.public : zone => subnet.cidr_block } == { "ap-northeast-1a" = "10.0.0.0/20", "ap-northeast-1c" = "10.0.16.0/20" }
    error_message = "the public subnets are not the first blocks of the network, one for each zone"
  }

  assert {
    condition     = { for zone, subnet in aws_subnet.private : zone => subnet.cidr_block } == { "ap-northeast-1a" = "10.0.128.0/20", "ap-northeast-1c" = "10.0.144.0/20" }
    error_message = "the private subnets are not the blocks of the upper half of the network, one for each zone"
  }
}

run "no_subnet_gives_an_instance_a_public_address" {
  command = plan

  assert {
    condition     = alltrue([for subnet in merge(aws_subnet.public, aws_subnet.private) : subnet.map_public_ip_on_launch != true])
    error_message = "a subnet gives its instances a public address"
  }
}

run "each_zone_has_a_nat_gateway_in_its_public_subnet" {
  command = apply

  assert {
    condition     = { for zone, gateway in aws_nat_gateway.egress : zone => gateway.subnet_id } == { for zone, subnet in aws_subnet.public : zone => subnet.id }
    error_message = "a zone has no NAT gateway in its own public subnet"
  }

  assert {
    condition     = { for zone, gateway in aws_nat_gateway.egress : zone => gateway.allocation_id } == { for zone, address in aws_eip.egress : zone => address.id }
    error_message = "a NAT gateway does not have the address of its zone"
  }
}

run "a_private_subnet_leaves_through_the_nat_gateway_of_its_own_zone" {
  command = apply

  assert {
    condition     = { for zone, table in aws_route_table.private : zone => one(table.route).nat_gateway_id } == { for zone, gateway in aws_nat_gateway.egress : zone => gateway.id }
    error_message = "the route table of a private subnet does not name the NAT gateway of its zone"
  }

  assert {
    condition     = alltrue([for table in aws_route_table.private : one(table.route).cidr_block == "0.0.0.0/0"])
    error_message = "the route table of a private subnet has no default route"
  }

  assert {
    condition     = { for zone, association in aws_route_table_association.private : zone => [association.subnet_id, association.route_table_id] } == { for zone, subnet in aws_subnet.private : zone => [subnet.id, aws_route_table.private[zone].id] }
    error_message = "a private subnet does not use the route table of its zone"
  }
}

run "the_public_subnets_leave_through_the_internet_gateway" {
  command = apply

  assert {
    condition     = one(aws_route_table.public.route).cidr_block == "0.0.0.0/0" && one(aws_route_table.public.route).gateway_id == aws_internet_gateway.this.id
    error_message = "the public route table has no default route to the internet gateway"
  }

  assert {
    condition     = { for zone, association in aws_route_table_association.public : zone => [association.subnet_id, association.route_table_id] } == { for zone, subnet in aws_subnet.public : zone => [subnet.id, aws_route_table.public.id] }
    error_message = "a public subnet does not use the public route table"
  }
}

run "a_third_zone_gets_a_nat_gateway_of_its_own" {
  command = plan

  variables {
    zones = ["ap-northeast-1a", "ap-northeast-1c", "ap-northeast-1d"]
  }

  assert {
    condition     = length(aws_nat_gateway.egress) == 3 && length(aws_eip.egress) == 3 && length(aws_route_table.private) == 3
    error_message = "the network does not create a NAT gateway, an address and a private route table for each zone"
  }
}

run "the_cluster_finds_the_subnets_for_its_load_balancers" {
  command = plan

  assert {
    condition     = alltrue([for subnet in aws_subnet.public : subnet.tags["kubernetes.io/role/elb"] == "1" && subnet.tags["kubernetes.io/cluster/jaypay-dev"] == "shared"])
    error_message = "a public subnet does not carry the tags of an internet-facing load balancer"
  }

  assert {
    condition     = alltrue([for subnet in aws_subnet.private : subnet.tags["kubernetes.io/role/internal-elb"] == "1" && subnet.tags["kubernetes.io/cluster/jaypay-dev"] == "shared"])
    error_message = "a private subnet does not carry the tags of an internal load balancer"
  }
}

run "the_default_security_group_allows_nothing" {
  command = plan

  assert {
    condition     = length(aws_default_security_group.closed.ingress) == 0 && length(aws_default_security_group.closed.egress) == 0
    error_message = "the default security group of the network has a rule"
  }
}

run "the_network_writes_a_flow_log_of_all_traffic_to_a_log_group_of_the_module" {
  command = plan

  assert {
    condition     = aws_flow_log.this.traffic_type == "ALL" && aws_flow_log.this.log_destination_type == "cloud-watch-logs"
    error_message = "the network writes no flow log of all traffic to CloudWatch Logs"
  }

  assert {
    condition     = aws_cloudwatch_log_group.flow.name == "/aws/vpc/jaypay-dev/flow" && aws_cloudwatch_log_group.flow.retention_in_days == 7
    error_message = "the flow log goes to a group the module does not own, or is kept without an end"
  }

  assert {
    condition     = jsondecode(aws_iam_role.flow.assume_role_policy).Statement[0].Principal.Service == "vpc-flow-logs.amazonaws.com"
    error_message = "the role of the flow log is not for the flow logs of a VPC"
  }
}

run "the_log_group_of_the_flow_log_is_encrypted_with_a_key_that_only_cloudwatch_logs_uses_for_that_group" {
  command = plan

  assert {
    condition     = aws_kms_key.logs.enable_key_rotation && aws_kms_key.logs.deletion_window_in_days == 7
    error_message = "the key of the logs does not rotate, or outlives a destroy by more than 7 days"
  }

  assert {
    condition     = [for statement in jsondecode(aws_kms_key.logs.policy).Statement : statement.Condition.ArnEquals["kms:EncryptionContext:aws:logs:arn"] if try(statement.Principal.Service, "") == "logs.ap-northeast-1.amazonaws.com"] == ["arn:aws:logs:ap-northeast-1:000000000000:log-group:/aws/vpc/jaypay-dev/flow"]
    error_message = "CloudWatch Logs may not use the key, or may use it for another log group"
  }

  assert {
    condition     = [for statement in jsondecode(aws_kms_key.logs.policy).Statement : statement.Action if try(statement.Principal.AWS, "") == "arn:aws:iam::000000000000:root"] == ["kms:*"]
    error_message = "the account does not administer the key"
  }
}

run "one_zone_is_refused" {
  command = plan

  variables {
    zones = ["ap-northeast-1a"]
  }

  expect_failures = [var.zones]
}

run "a_network_too_small_for_its_subnets_is_refused" {
  command = plan

  variables {
    cidr = "10.0.0.0/24"
  }

  expect_failures = [var.cidr]
}
