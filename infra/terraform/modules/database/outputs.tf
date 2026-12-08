output "endpoint" {
  description = "The address of the writer of the cluster."
  value       = aws_rds_cluster.this.endpoint
}

output "port" {
  description = "The port of the database."
  value       = aws_rds_cluster.this.port
}

output "administrator" {
  description = "The user name of the administrator of the database."
  value       = aws_rds_cluster.this.master_username
}

output "administrator_secret" {
  description = "The ARN of the secret in Secrets Manager in which AWS keeps the password of the administrator."
  value       = one(aws_rds_cluster.this.master_user_secret[*].secret_arn)
}

output "security_group" {
  description = "The id of the security group of the database."
  value       = aws_security_group.this.id
}
