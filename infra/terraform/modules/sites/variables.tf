variable "name" {
  description = "The start of the names of the load balancer, of its security group and of the target group of each site."
  type        = string
}

variable "zone" {
  description = "The name of a public hosted zone of Route 53 that exists. The module adds the records of the certificate and of the sites to it."
  type        = string
}

variable "sites" {
  description = "The sites. Each names the host it gets under the zone and the node port on which the nodes serve it."
  type = map(object({
    host      = string
    node_port = number
  }))

  validation {
    condition     = alltrue([for site in var.sites : site.node_port >= 30000 && site.node_port <= 32767])
    error_message = "A node port is between 30000 and 32767."
  }

  validation {
    condition     = length(distinct([for site in var.sites : site.host])) == length(var.sites) && length(distinct([for site in var.sites : site.node_port])) == length(var.sites)
    error_message = "Each site has its own host and its own node port."
  }
}

variable "network" {
  description = "The id of the VPC that holds the security group of the load balancer and the target groups."
  type        = string
}

variable "subnets" {
  description = "The ids of the public subnets of the load balancer, in at least two availability zones."
  type        = list(string)

  validation {
    condition     = length(var.subnets) >= 2
    error_message = "A load balancer needs subnets in two availability zones."
  }
}

variable "nodes" {
  description = "The security group of the nodes, which gets a rule for each node port, and the Auto Scaling group of the nodes, which is the target of each site."
  type = object({
    security_group    = string
    autoscaling_group = string
  })
}

variable "allowed" {
  description = "The address blocks that reach the load balancer on the ports 443 and 80."
  type        = list(string)

  validation {
    condition     = length(var.allowed) > 0 && alltrue([for block in var.allowed : can(cidrhost(block, 0))])
    error_message = "Name at least one address block that may reach the sites, such as 203.0.113.7/32."
  }
}
