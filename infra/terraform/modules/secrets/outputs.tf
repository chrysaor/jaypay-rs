output "stored" {
  value = { for key, secret in aws_secretsmanager_secret.stored : key => secret.name }
}

output "role" {
  value = aws_iam_role.operator.arn
}
