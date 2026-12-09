variable "name" {
  description = "The name of the VPC. The names of its subnets, gateways, route tables, flow log role and log group hold it."
  type        = string
}

variable "cidr" {
  description = "The IPv4 block of the VPC, /20 or larger. Each subnet takes a sixteenth of it."
  type        = string
  default     = "10.0.0.0/16"

  validation {
    condition     = can(cidrhost(var.cidr, 0)) && tonumber(split("/", var.cidr)[1]) <= 20
    error_message = "The network is an IPv4 block of /20 or larger, so that each of its subnets holds the pods of a node group."
  }
}

variable "zones" {
  description = "The two to four availability zones. Each gets a public subnet, a private subnet and a NAT gateway."
  type        = list(string)

  validation {
    condition     = length(var.zones) >= 2 && length(var.zones) <= 4 && length(distinct(var.zones)) == length(var.zones)
    error_message = "The network spans two to four different availability zones, because EKS and Aurora each need two."
  }
}

variable "cluster" {
  description = "The name of the EKS cluster. Every subnet carries the tag `kubernetes.io/cluster/<cluster>`, by which the cluster finds the subnets for its load balancers."
  type        = string
}

variable "log_retention_days" {
  description = "The number of days the log group keeps the flow log."
  type        = number
  default     = 7
}
