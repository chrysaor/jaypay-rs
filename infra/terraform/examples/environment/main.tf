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
    region       = "ap-northeast-1"
    use_lockfile = true
  }
}

variable "region" {
  type    = string
  default = "ap-northeast-1"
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

variable "name" {
  type    = string
  default = "jaypay-dev"
}

variable "api_access" {
  type    = set(string)
  default = ["203.0.113.7/32"]
}

variable "administrators" {
  type    = set(string)
  default = []
}

variable "zone" {
  type    = string
  default = "jaypay.example.net"
}

variable "site_access" {
  type    = list(string)
  default = ["203.0.113.7/32"]
}

module "network" {
  source = "../../modules/network"

  name    = var.name
  cluster = var.name
  zones   = ["${var.region}a", "${var.region}c"]
}

module "cluster" {
  source = "../../modules/cluster"

  name               = var.name
  kubernetes_version = "1.36"
  subnets            = module.network.private_subnets
  api_access         = var.api_access
  administrators     = var.administrators

  nodes = {
    instance_types = ["t4g.large"]
    ami_type       = "AL2023_ARM_64_STANDARD"
    count          = 2
  }
}

module "database" {
  source = "../../modules/database"

  name               = var.name
  engine_version     = "18.4"
  network            = module.network.id
  subnets            = module.network.private_subnets
  clients            = { nodes = module.cluster.security_group }
  kept_after_destroy = false
}

module "secrets" {
  source = "../../modules/secrets"

  name               = var.name
  cluster            = module.cluster.name
  stored             = ["platform", "dev"]
  readable           = { database = module.database.administrator_secret }
  kept_after_destroy = false
}

module "sites" {
  source = "../../modules/sites"

  name = var.name
  zone = var.zone
  sites = {
    web        = { host = "app", node_port = 30090 }
    admin      = { host = "admin", node_port = 30091 }
    partner    = { host = "partner", node_port = 30094 }
    settlement = { host = "settlement", node_port = 30097 }
  }
  network = module.network.id
  subnets = module.network.public_subnets
  nodes   = { security_group = module.cluster.security_group, autoscaling_group = module.cluster.node_autoscaling_group }
  allowed = var.site_access
}

output "sites" {
  value = module.sites.addresses
}

output "database" {
  value = module.database.endpoint
}

output "database_administrator_secret" {
  value = module.database.administrator_secret
}

output "secrets" {
  value = module.secrets.stored
}

output "cluster" {
  value = module.cluster.name
}
