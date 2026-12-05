locals {
  hosts = { for key, site in var.sites : key => "${site.host}.${var.zone}" }
  first = sort(values(local.hosts))[0]
  entry = { https = 443, http = 80 }
  open  = { for pair in setproduct(keys(local.entry), var.allowed) : "${pair[0]} ${pair[1]}" => { port = local.entry[pair[0]], block = pair[1] } }
}

data "aws_route53_zone" "this" {
  name         = var.zone
  private_zone = false
}

resource "aws_acm_certificate" "this" {
  domain_name               = local.first
  subject_alternative_names = [for host in sort(values(local.hosts)) : host if host != local.first]
  validation_method         = "DNS"

  lifecycle {
    create_before_destroy = true
  }
}

resource "aws_route53_record" "validation" {
  for_each = local.hosts

  zone_id         = data.aws_route53_zone.this.zone_id
  name            = one([for option in aws_acm_certificate.this.domain_validation_options : option.resource_record_name if option.domain_name == each.value])
  type            = one([for option in aws_acm_certificate.this.domain_validation_options : option.resource_record_type if option.domain_name == each.value])
  records         = [one([for option in aws_acm_certificate.this.domain_validation_options : option.resource_record_value if option.domain_name == each.value])]
  ttl             = 60
  allow_overwrite = true
}

resource "aws_acm_certificate_validation" "this" {
  certificate_arn         = aws_acm_certificate.this.arn
  validation_record_fqdns = [for record in aws_route53_record.validation : record.fqdn]
}

resource "aws_security_group" "balancer" {
  name        = "${var.name}-sites"
  description = "The load balancer of the sites of ${var.name}"
  vpc_id      = var.network

  tags = { Name = "${var.name}-sites" }
}

resource "aws_vpc_security_group_ingress_rule" "open" {
  for_each = local.open

  security_group_id = aws_security_group.balancer.id
  description       = "Port ${each.value.port} from ${each.value.block}"
  cidr_ipv4         = each.value.block
  ip_protocol       = "tcp"
  from_port         = each.value.port
  to_port           = each.value.port
}

resource "aws_vpc_security_group_egress_rule" "to_the_nodes" {
  for_each = var.sites

  security_group_id            = aws_security_group.balancer.id
  description                  = "The node port of ${each.key}"
  referenced_security_group_id = var.nodes.security_group
  ip_protocol                  = "tcp"
  from_port                    = each.value.node_port
  to_port                      = each.value.node_port
}

resource "aws_vpc_security_group_ingress_rule" "from_the_balancer" {
  for_each = var.sites

  security_group_id            = var.nodes.security_group
  description                  = "The node port of ${each.key} from the load balancer"
  referenced_security_group_id = aws_security_group.balancer.id
  ip_protocol                  = "tcp"
  from_port                    = each.value.node_port
  to_port                      = each.value.node_port
}

resource "aws_lb" "this" {
  name                       = "${var.name}-sites"
  load_balancer_type         = "application"
  internal                   = false
  subnets                    = var.subnets
  security_groups            = [aws_security_group.balancer.id]
  drop_invalid_header_fields = true
}

resource "aws_lb_target_group" "site" {
  for_each = var.sites

  name                 = "${var.name}-${each.key}"
  port                 = each.value.node_port
  protocol             = "HTTP"
  target_type          = "instance"
  vpc_id               = var.network
  deregistration_delay = 30

  health_check {
    path                = "/"
    matcher             = "200-499"
    interval            = 15
    timeout             = 5
    healthy_threshold   = 2
    unhealthy_threshold = 3
  }
}

resource "aws_autoscaling_attachment" "site" {
  for_each = var.sites

  autoscaling_group_name = var.nodes.autoscaling_group
  lb_target_group_arn    = aws_lb_target_group.site[each.key].arn
}

resource "aws_lb_listener" "https" {
  load_balancer_arn = aws_lb.this.arn
  port              = local.entry.https
  protocol          = "HTTPS"
  ssl_policy        = "ELBSecurityPolicy-TLS13-1-2-2021-06"
  certificate_arn   = aws_acm_certificate_validation.this.certificate_arn

  default_action {
    type = "fixed-response"

    fixed_response {
      content_type = "text/plain"
      status_code  = "404"
    }
  }
}

resource "aws_lb_listener_rule" "site" {
  for_each = var.sites

  listener_arn = aws_lb_listener.https.arn

  action {
    type             = "forward"
    target_group_arn = aws_lb_target_group.site[each.key].arn
  }

  condition {
    host_header {
      values = [local.hosts[each.key]]
    }
  }
}

resource "aws_lb_listener" "http" {
  load_balancer_arn = aws_lb.this.arn
  port              = local.entry.http
  protocol          = "HTTP"

  default_action {
    type = "redirect"

    redirect {
      port        = "443"
      protocol    = "HTTPS"
      status_code = "HTTP_301"
    }
  }
}

resource "aws_route53_record" "site" {
  for_each = local.hosts

  zone_id = data.aws_route53_zone.this.zone_id
  name    = each.value
  type    = "A"

  alias {
    name                   = aws_lb.this.dns_name
    zone_id                = aws_lb.this.zone_id
    evaluate_target_health = false
  }
}
