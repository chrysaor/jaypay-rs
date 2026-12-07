variable "name" {
  type = string
}

variable "cluster" {
  type = string
}

variable "stored" {
  type = set(string)
}

variable "readable" {
  type    = map(string)
  default = {}
}

variable "operator" {
  type = object({
    namespace       = optional(string, "external-secrets")
    service_account = optional(string, "external-secrets")
  })
  default = {}
}

variable "kept_after_destroy" {
  type    = bool
  default = true
}
