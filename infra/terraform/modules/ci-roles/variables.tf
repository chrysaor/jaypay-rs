variable "name" {
  type = string
}

variable "repository" {
  type = string

  validation {
    condition     = can(regex("^repo:[A-Za-z0-9_.@-]+/[A-Za-z0-9_.@-]+$", var.repository))
    error_message = "The repository is the prefix of the subject of its jobs, such as repo:owner@1/name@2, without a wildcard and without what follows the repository."
  }
}

variable "environment" {
  type = string

  validation {
    condition     = can(regex("^[A-Za-z0-9_-]+$", var.environment))
    error_message = "The environment is the name of one GitHub environment."
  }
}

variable "branch" {
  type    = string
  default = "main"

  validation {
    condition     = can(regex("^[A-Za-z0-9_./-]+$", var.branch))
    error_message = "The branch is the name of one branch."
  }
}

variable "provider_exists" {
  type    = bool
  default = false
}

variable "state" {
  type = object({
    bucket = string
    object = string
    key    = string
  })
}

variable "state_policy" {
  type = string
}

variable "plan_policies" {
  type    = list(string)
  default = ["arn:aws:iam::aws:policy/ReadOnlyAccess"]
}

variable "apply_policies" {
  type = list(string)

  validation {
    condition     = length(var.apply_policies) > 0
    error_message = "The role that applies needs at least one policy."
  }
}
