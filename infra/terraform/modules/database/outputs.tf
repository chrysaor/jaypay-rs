output "endpoint" {
  value = aws_rds_cluster.this.endpoint
}

output "port" {
  value = aws_rds_cluster.this.port
}

output "administrator" {
  value = aws_rds_cluster.this.master_username
}

output "administrator_secret" {
  value = one(aws_rds_cluster.this.master_user_secret[*].secret_arn)
}

output "security_group" {
  value = aws_security_group.this.id
}
