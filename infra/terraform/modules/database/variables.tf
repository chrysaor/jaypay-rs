variable "name" {
  type = string
}

variable "engine_version" {
  type = string

  validation {
    condition     = can(regex("^[0-9]+\\.[0-9]+$", var.engine_version))
    error_message = "The engine version is a major and a minor version of PostgreSQL, such as 18.4."
  }
}

variable "network" {
  type = string
}

variable "subnets" {
  type = list(string)

  validation {
    condition     = length(var.subnets) >= 2
    error_message = "Aurora needs subnets in two availability zones."
  }
}

variable "clients" {
  type = map(string)
}

variable "administrator" {
  type    = string
  default = "jaypay"
}

variable "capacity" {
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
  type    = bool
  default = true
}

variable "backup_days" {
  type    = number
  default = 7
}
