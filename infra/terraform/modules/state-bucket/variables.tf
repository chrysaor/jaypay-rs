variable "name" {
  description = "The name of the S3 bucket that holds the state. The alias of its KMS key and the name of each policy start with it."
  type        = string
}

variable "environments" {
  description = "The names of the environments. Each gets the state key `jaypay/<environment>/terraform.tfstate` and an IAM policy for that state alone."
  type        = set(string)

  validation {
    condition     = alltrue([for environment in var.environments : can(regex("^[a-z][a-z0-9-]*$", environment))])
    error_message = "An environment name starts with a lower-case letter and holds only lower-case letters, digits and hyphens."
  }
}
