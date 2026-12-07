locals {
  read_actions = ["secretsmanager:GetSecretValue", "secretsmanager:DescribeSecret"]
  readable     = concat([for secret in aws_secretsmanager_secret.stored : secret.arn], values(var.readable))
}

resource "aws_kms_key" "stored" {
  description             = "Encrypts the stored secrets of ${var.name}"
  enable_key_rotation     = true
  deletion_window_in_days = 7
}

resource "aws_secretsmanager_secret" "stored" {
  for_each = var.stored

  name                    = "${var.name}/${each.key}"
  description             = "The secret values of ${each.key} in ${var.name}"
  kms_key_id              = aws_kms_key.stored.arn
  recovery_window_in_days = var.kept_after_destroy ? 30 : 0
}

data "aws_iam_policy_document" "assumed_by_a_pod" {
  statement {
    actions = ["sts:AssumeRole", "sts:TagSession"]

    principals {
      type        = "Service"
      identifiers = ["pods.eks.amazonaws.com"]
    }
  }
}

data "aws_iam_policy_document" "read" {
  statement {
    actions   = local.read_actions
    resources = local.readable
  }

  statement {
    actions   = ["kms:Decrypt"]
    resources = [aws_kms_key.stored.arn]
  }
}

resource "aws_iam_role" "operator" {
  name               = "${var.name}-secrets"
  assume_role_policy = data.aws_iam_policy_document.assumed_by_a_pod.json
}

resource "aws_iam_role_policy" "read" {
  name   = "read-the-secrets"
  role   = aws_iam_role.operator.name
  policy = data.aws_iam_policy_document.read.json
}

resource "aws_eks_pod_identity_association" "operator" {
  cluster_name    = var.cluster
  namespace       = var.operator.namespace
  service_account = var.operator.service_account
  role_arn        = aws_iam_role.operator.arn
}
