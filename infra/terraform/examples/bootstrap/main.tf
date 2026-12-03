terraform {
  required_version = ">= 1.10"

  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "~> 6.0"
    }
  }
}

variable "region" {
  type    = string
  default = "ap-northeast-2"
}

variable "bucket" {
  type    = string
  default = "example-terraform-state"
}

provider "aws" {
  region = var.region

  default_tags {
    tags = {
      Project   = "jaypay"
      ManagedBy = "terraform"
    }
  }
}

module "state" {
  source = "../../modules/state-bucket"

  name         = var.bucket
  environments = ["dev"]
}

output "bucket" {
  value = module.state.bucket
}

output "keys" {
  value = module.state.keys
}

output "policies" {
  value = module.state.policies
}
