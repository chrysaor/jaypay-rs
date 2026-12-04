mock_provider "aws" {}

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

run "the_private_subnets_leave_through_one_nat_gateway_and_the_public_ones_through_the_internet_gateway" {
  command = plan

  assert {
    condition     = one(aws_route_table.private.route).cidr_block == "0.0.0.0/0" && one(aws_route_table.public.route).cidr_block == "0.0.0.0/0"
    error_message = "a route table has no default route"
  }

  assert {
    condition     = length(aws_route_table_association.private) == 2 && length(aws_route_table_association.public) == 2
    error_message = "a subnet has no route table"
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
