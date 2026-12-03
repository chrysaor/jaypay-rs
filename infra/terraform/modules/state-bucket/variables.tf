variable "name" {
  type = string
}

variable "environments" {
  type = set(string)

  validation {
    condition     = alltrue([for environment in var.environments : can(regex("^[a-z][a-z0-9-]*$", environment))])
    error_message = "An environment name starts with a lower-case letter and holds only lower-case letters, digits and hyphens."
  }
}
