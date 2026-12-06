variable "name" {
  type = string
}

variable "cidr" {
  type    = string
  default = "10.0.0.0/16"

  validation {
    condition     = can(cidrhost(var.cidr, 0)) && tonumber(split("/", var.cidr)[1]) <= 20
    error_message = "The network is an IPv4 block of /20 or larger, so that each of its subnets holds the pods of a node group."
  }
}

variable "zones" {
  type = list(string)

  validation {
    condition     = length(var.zones) >= 2 && length(var.zones) <= 4 && length(distinct(var.zones)) == length(var.zones)
    error_message = "The network spans two to four different availability zones, because EKS and Aurora each need two."
  }
}

variable "cluster" {
  type = string
}

variable "log_retention_days" {
  type    = number
  default = 7
}
