variable "name" {
  description = "The identifier of the Aurora cluster and the name of its subnet group. The names of its instance, its security group and its last snapshot start with it."
  type        = string
}

variable "engine_version" {
  description = "The major and the minor version of PostgreSQL, such as 18.4."
  type        = string

  validation {
    condition     = can(regex("^[0-9]+\\.[0-9]+$", var.engine_version))
    error_message = "The engine version is a major and a minor version of PostgreSQL, such as 18.4."
  }
}

variable "network" {
  description = "The id of the VPC that holds the security group of the database."
  type        = string
}

variable "subnets" {
  description = "The ids of the subnets of the database, in at least two availability zones."
  type        = list(string)

  validation {
    condition     = length(var.subnets) >= 2
    error_message = "Aurora needs subnets in two availability zones."
  }
}

variable "clients" {
  description = "The ids of the security groups that reach the database on port 5432. The key of each names the client in the description of its rule."
  type        = map(string)
}

variable "administrator" {
  description = "The user name of the administrator of the database."
  type        = string
  default     = "jaypay"
}

variable "capacity" {
  description = "The lowest and the highest capacity in ACU, and the seconds without a connection after which the instance pauses when the lowest capacity is 0."
  type = object({
    min                 = optional(number, 0)
    max                 = optional(number, 2)
    pause_after_seconds = optional(number, 300)
  })
  default = {}

  validation {
    condition     = var.capacity.min >= 0 && var.capacity.max >= 1 && var.capacity.max >= var.capacity.min
    error_message = "The capacity goes from 0 ACU or more up to at least 1 ACU."
  }

  validation {
    condition     = var.capacity.pause_after_seconds >= 300 && var.capacity.pause_after_seconds <= 86400
    error_message = "An instance pauses after 300 to 86400 seconds without a connection."
  }
}

variable "kept_after_destroy" {
  description = "Whether the cluster is protected against deletion and leaves a last snapshot. With false, `terraform destroy` removes it and leaves no snapshot."
  type        = bool
  default     = true
}

variable "backup_days" {
  description = "The number of days the backups are kept."
  type        = number
  default     = 7
}
