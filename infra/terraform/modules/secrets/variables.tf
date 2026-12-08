variable "name" {
  description = "The start of the name of each secret, `<name>/<stored name>`, and of the role `<name>-secrets`."
  type        = string
}

variable "cluster" {
  description = "The name of the EKS cluster in which the service account of External Secrets Operator gets the role through pod identity."
  type        = string
}

variable "stored" {
  description = "The names for which the module creates a secret `<name>/<stored name>` without a value."
  type        = set(string)
}

variable "readable" {
  description = "The ARNs of secrets made elsewhere that the role may also read, such as the password of the database administrator. The module does not use the keys."
  type        = map(string)
  default     = {}
}

variable "operator" {
  description = "The namespace and the service account of External Secrets Operator, which get the role."
  type = object({
    namespace       = optional(string, "external-secrets")
    service_account = optional(string, "external-secrets")
  })
  default = {}
}

variable "kept_after_destroy" {
  description = "Whether a destroyed secret is kept for 30 days. With false, it is gone at once and its name is free."
  type        = bool
  default     = true
}
