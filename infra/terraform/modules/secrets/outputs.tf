output "stored" {
  description = "The name of each secret in Secrets Manager, by its name in `stored`."
  value       = { for key, secret in aws_secretsmanager_secret.stored : key => secret.name }
}

output "role" {
  description = "The ARN of the role with which External Secrets Operator reads the secrets."
  value       = aws_iam_role.operator.arn
}
