data "aws_caller_identity" "current" {}

data "aws_partition" "current" {}

locals {
  issuer   = "token.actions.githubusercontent.com"
  provider = var.provider_exists ? "arn:${data.aws_partition.current.partition}:iam::${data.aws_caller_identity.current.account_id}:oidc-provider/${local.issuer}" : aws_iam_openid_connect_provider.github[0].arn

  plan_subjects  = ["${var.repository}:pull_request", "${var.repository}:ref:refs/heads/${var.branch}"]
  apply_subjects = ["${var.repository}:environment:${var.environment}"]

  trust = {
    for role, subjects in { plan = local.plan_subjects, apply = local.apply_subjects } : role => jsonencode({
      Version = "2012-10-17"
      Statement = [{
        Effect    = "Allow"
        Action    = "sts:AssumeRoleWithWebIdentity"
        Principal = { Federated = local.provider }
        Condition = {
          StringEquals = {
            "${local.issuer}:aud" = "sts.amazonaws.com"
            "${local.issuer}:sub" = subjects
          }
        }
      }]
    })
  }

  bucket = "arn:${data.aws_partition.current.partition}:s3:::${var.state.bucket}"

  read_the_state = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Sid       = "FindTheState"
        Effect    = "Allow"
        Action    = "s3:ListBucket"
        Resource  = [local.bucket]
        Condition = { StringLike = { "s3:prefix" = [var.state.object] } }
      },
      {
        Sid      = "ReadTheState"
        Effect   = "Allow"
        Action   = "s3:GetObject"
        Resource = ["${local.bucket}/${var.state.object}"]
      },
      {
        Sid      = "DecryptTheState"
        Effect   = "Allow"
        Action   = "kms:Decrypt"
        Resource = [var.state.key]
      },
    ]
  })
}

resource "aws_iam_openid_connect_provider" "github" {
  count = var.provider_exists ? 0 : 1

  url            = "https://${local.issuer}"
  client_id_list = ["sts.amazonaws.com"]
}

resource "aws_iam_role" "plan" {
  name                 = "${var.name}-plan"
  assume_role_policy   = local.trust.plan
  max_session_duration = 3600
}

resource "aws_iam_role_policy" "plan_reads_the_state" {
  name   = "read-the-state"
  role   = aws_iam_role.plan.id
  policy = local.read_the_state
}

resource "aws_iam_role_policy_attachment" "plan" {
  for_each = toset(var.plan_policies)

  role       = aws_iam_role.plan.name
  policy_arn = each.value
}

resource "aws_iam_role" "apply" {
  name                 = "${var.name}-apply"
  assume_role_policy   = local.trust.apply
  max_session_duration = 3600
}

resource "aws_iam_role_policy_attachment" "apply" {
  for_each = toset(var.apply_policies)

  role       = aws_iam_role.apply.name
  policy_arn = each.value
}

resource "aws_iam_role_policy_attachment" "apply_writes_the_state" {
  role       = aws_iam_role.apply.name
  policy_arn = var.state_policy
}
