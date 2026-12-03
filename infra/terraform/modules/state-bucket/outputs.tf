output "bucket" {
  value = aws_s3_bucket.state.bucket
}

output "keys" {
  value = local.keys
}

output "policies" {
  value = { for environment, policy in aws_iam_policy.environment : environment => policy.arn }
}

output "key" {
  value = aws_kms_key.state.arn
}
