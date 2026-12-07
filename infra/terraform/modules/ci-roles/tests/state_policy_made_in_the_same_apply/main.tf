terraform {
  required_version = ">= 1.10"

  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "~> 6.0"
    }
  }
}

resource "terraform_data" "policy" {
  input = "arn:aws:iam::111122223333:policy/made-in-the-same-apply"
}

module "roles" {
  source = "../.."

  name           = "jaypay-dev"
  repository     = "repo:example@1/environments@2"
  environment    = "dev"
  state          = { bucket = "example-state", object = "jaypay/dev/terraform.tfstate", key = "arn:aws:kms:ap-northeast-1:111122223333:key/example" }
  state_policy   = terraform_data.policy.output
  apply_policies = ["arn:aws:iam::aws:policy/AdministratorAccess"]
}

output "apply_role" {
  value = module.roles.apply_role
}
