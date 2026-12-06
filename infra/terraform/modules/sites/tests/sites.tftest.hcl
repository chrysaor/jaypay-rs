mock_provider "aws" {}

variables {
  name = "jaypay-dev"
  zone = "jaypay.example.net"
  sites = {
    web        = { host = "app", node_port = 30090 }
    admin      = { host = "admin", node_port = 30091 }
    partner    = { host = "partner", node_port = 30094 }
    settlement = { host = "settlement", node_port = 30097 }
  }
  network = "vpc-example"
  subnets = ["subnet-a", "subnet-c"]
  nodes   = { security_group = "sg-nodes", autoscaling_group = "eks-nodes" }
  allowed = ["203.0.113.7/32"]
}

run "each_site_has_an_address_under_the_zone_over_https" {
  command = plan

  assert {
    condition     = output.addresses == { admin = "https://admin.jaypay.example.net", partner = "https://partner.jaypay.example.net", settlement = "https://settlement.jaypay.example.net", web = "https://app.jaypay.example.net" }
    error_message = "the addresses are not one host per site under the zone"
  }

  assert {
    condition     = { for key, record in aws_route53_record.site : key => record.name } == { admin = "admin.jaypay.example.net", partner = "partner.jaypay.example.net", settlement = "settlement.jaypay.example.net", web = "app.jaypay.example.net" }
    error_message = "a site has no DNS record of its host"
  }
}

run "one_certificate_names_every_host_and_is_validated_through_the_zone" {
  command = plan

  assert {
    condition     = setunion([aws_acm_certificate.this.domain_name], aws_acm_certificate.this.subject_alternative_names) == toset(["admin.jaypay.example.net", "app.jaypay.example.net", "partner.jaypay.example.net", "settlement.jaypay.example.net"])
    error_message = "the certificate does not name the four hosts"
  }

  assert {
    condition     = aws_acm_certificate.this.validation_method == "DNS" && length(aws_route53_record.validation) == 4
    error_message = "the certificate is not validated with a record for each host"
  }
}

run "the_load_balancer_ends_tls_and_sends_http_to_https" {
  command = plan

  assert {
    condition     = aws_lb.this.load_balancer_type == "application" && aws_lb.this.internal == false && aws_lb.this.drop_invalid_header_fields == true
    error_message = "the load balancer is not a public application load balancer that drops invalid headers"
  }

  assert {
    condition     = aws_lb_listener.https.port == 443 && aws_lb_listener.https.protocol == "HTTPS" && aws_lb_listener.https.ssl_policy == "ELBSecurityPolicy-TLS13-1-2-2021-06"
    error_message = "the listener on 443 does not end TLS 1.2 or newer"
  }

  assert {
    condition     = aws_lb_listener.https.default_action[0].type == "fixed-response" && aws_lb_listener.https.default_action[0].fixed_response[0].status_code == "404"
    error_message = "a host that is no site gets something else than 404"
  }

  assert {
    condition     = aws_lb_listener.http.port == 80 && aws_lb_listener.http.default_action[0].type == "redirect" && aws_lb_listener.http.default_action[0].redirect[0].protocol == "HTTPS" && aws_lb_listener.http.default_action[0].redirect[0].status_code == "HTTP_301"
    error_message = "HTTP is not sent to HTTPS"
  }
}

run "each_host_goes_to_the_node_port_of_its_site" {
  command = plan

  assert {
    condition     = { for key, group in aws_lb_target_group.site : key => group.port } == { admin = 30091, partner = 30094, settlement = 30097, web = 30090 }
    error_message = "a target group does not point at the node port of its site"
  }

  assert {
    condition     = alltrue([for key, rule in aws_lb_listener_rule.site : one(one(rule.condition).host_header).values == toset(["${var.sites[key].host}.jaypay.example.net"])])
    error_message = "a rule does not match the host of its site"
  }

  assert {
    condition     = alltrue([for key, attachment in aws_autoscaling_attachment.site : attachment.autoscaling_group_name == "eks-nodes"])
    error_message = "the nodes are not the targets"
  }
}

run "only_the_allowed_addresses_reach_the_load_balancer_and_only_it_reaches_the_node_ports" {
  command = plan

  assert {
    condition     = { for key, rule in aws_vpc_security_group_ingress_rule.open : key => "${rule.cidr_ipv4} ${rule.from_port}-${rule.to_port}" } == { "http 203.0.113.7/32" = "203.0.113.7/32 80-80", "https 203.0.113.7/32" = "203.0.113.7/32 443-443" }
    error_message = "the load balancer is open to another address or port"
  }

  assert {
    condition     = alltrue([for key, rule in aws_vpc_security_group_ingress_rule.from_the_balancer : rule.security_group_id == "sg-nodes" && rule.cidr_ipv4 == null && rule.from_port == var.sites[key].node_port && rule.to_port == var.sites[key].node_port])
    error_message = "the nodes accept the node ports from something else than the load balancer"
  }
}

run "a_port_outside_the_node_port_range_is_refused" {
  command = plan

  variables {
    sites = { web = { host = "app", node_port = 8090 } }
  }

  expect_failures = [var.sites]
}

run "no_allowed_address_is_refused" {
  command = plan

  variables {
    allowed = []
  }

  expect_failures = [var.allowed]
}
