variable "name" {
  description = "The start of the names of the roles, `<name>-plan` and `<name>-apply`."
  type        = string
}

variable "repository" {
  description = "The start of the subject of every job of the repository, such as `repo:owner@1/name@2`, without a wildcard."
  type        = string

  validation {
    condition     = can(regex("^repo:[A-Za-z0-9_.@-]+/[A-Za-z0-9_.@-]+$", var.repository))
    error_message = "The repository is the prefix of the subject of its jobs, such as repo:owner@1/name@2, without a wildcard and without what follows the repository."
  }
}

variable "environment" {
  description = "The name of the GitHub environment whose jobs assume the role that applies."
  type        = string

  validation {
    condition     = can(regex("^[A-Za-z0-9_-]+$", var.environment))
    error_message = "The environment is the name of one GitHub environment."
  }
}

variable "branch" {
  description = "The branch whose jobs assume the role that plans, as the jobs of a pull request do."
  type        = string
  default     = "main"

  validation {
    condition     = can(regex("^[A-Za-z0-9_./-]+$", var.branch))
    error_message = "The branch is the name of one branch."
  }
}

variable "provider_exists" {
  description = "Whether the account already has the OpenID Connect provider of GitHub Actions. With false, the module creates it."
  type        = bool
  default     = false
}

variable "state" {
  description = "The bucket, the key of the object and the ARN of the KMS key of the state that the role that plans reads."
  type = object({
    bucket = string
    object = string
    key    = string
  })
}

variable "state_policy" {
  description = "The ARN of the policy of the state from `state-bucket`, which the role that applies gets."
  type        = string
}

variable "plan_policies" {
  description = "The ARNs of the policies of the role that plans."
  type        = list(string)
  default     = ["arn:aws:iam::aws:policy/ReadOnlyAccess"]
}

variable "apply_policies" {
  description = "The ARNs of the policies of the role that applies, at least one."
  type        = list(string)

  validation {
    condition     = length(var.apply_policies) > 0
    error_message = "The role that applies needs at least one policy."
  }
}
