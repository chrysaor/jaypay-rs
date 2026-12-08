variable "name" {
  description = "The name of the EKS cluster and of its node group. The names of its roles and of its log group hold it."
  type        = string
}

variable "kubernetes_version" {
  description = "The Kubernetes minor version of the cluster, such as 1.36."
  type        = string

  validation {
    condition     = can(regex("^1\\.[0-9]+$", var.kubernetes_version))
    error_message = "The Kubernetes version is a minor version such as 1.36."
  }
}

variable "subnets" {
  description = "The ids of the subnets of the cluster and its nodes, in at least two availability zones."
  type        = list(string)

  validation {
    condition     = length(var.subnets) >= 2
    error_message = "The cluster needs subnets in two availability zones."
  }
}

variable "api_access" {
  description = "The address blocks that reach the API of the cluster from outside the network. `0.0.0.0/0` is refused."
  type        = set(string)

  validation {
    condition     = length(var.api_access) > 0 && alltrue([for block in var.api_access : can(cidrhost(block, 0)) && block != "0.0.0.0/0"])
    error_message = "Name the address blocks that may reach the API of the cluster. The whole internet is not one of them."
  }
}

variable "administrators" {
  description = "The ARNs of the IAM principals that are administrators of the cluster through an access entry, besides the principal that applies."
  type        = set(string)
  default     = []
}

variable "nodes" {
  description = "The instance types, the AMI type, the fixed number and the disk size in GiB of the on-demand nodes of the one node group."
  type = object({
    instance_types = list(string)
    ami_type       = string
    count          = number
    disk_gib       = optional(number, 40)
  })

  validation {
    condition     = var.nodes.count >= 1 && length(var.nodes.instance_types) > 0
    error_message = "The node group has at least one node and one instance type."
  }
}

variable "log_retention_days" {
  description = "The number of days the log group keeps the logs of the control plane."
  type        = number
  default     = 7
}
