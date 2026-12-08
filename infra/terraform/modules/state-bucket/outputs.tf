output "bucket" {
  description = "The name of the state bucket, for the backend of an environment."
  value       = aws_s3_bucket.state.bucket
}

output "keys" {
  description = "The key of the state object of each environment, by the name of the environment."
  value       = local.keys
}

output "policies" {
  description = "The ARN of the IAM policy of each environment, by the name of the environment, to attach to the person or the role that applies it."
  value       = { for environment, policy in aws_iam_policy.environment : environment => policy.arn }
}

output "key" {
  description = "The ARN of the KMS key that encrypts the bucket, which `ci-roles` takes as `state.key`."
  value       = aws_kms_key.state.arn
}
