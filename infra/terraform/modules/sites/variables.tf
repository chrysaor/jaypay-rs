variable "name" {
  type = string
}

variable "zone" {
  type = string
}

variable "sites" {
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
  type = string
}

variable "subnets" {
  type = list(string)

  validation {
    condition     = length(var.subnets) >= 2
    error_message = "A load balancer needs subnets in two availability zones."
  }
}

variable "nodes" {
  type = object({
    security_group    = string
    autoscaling_group = string
  })
}

variable "allowed" {
  type = list(string)

  validation {
    condition     = length(var.allowed) > 0 && alltrue([for block in var.allowed : can(cidrhost(block, 0))])
    error_message = "Name at least one address block that may reach the sites, such as 203.0.113.7/32."
  }
}
