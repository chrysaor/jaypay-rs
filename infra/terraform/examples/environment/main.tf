terraform {
  required_version = ">= 1.10"

  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "~> 6.0"
    }
  }

  backend "s3" {
    bucket       = "example-terraform-state"
    key          = "jaypay/dev/terraform.tfstate"
    region       = "ap-northeast-2"
    use_lockfile = true
  }
}

variable "region" {
  type    = string
  default = "ap-northeast-2"
}

provider "aws" {
  region = var.region

  default_tags {
    tags = {
      Project     = "jaypay"
      Environment = "dev"
      ManagedBy   = "terraform"
    }
  }
}
