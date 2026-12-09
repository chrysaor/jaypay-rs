output "plan_role" {
  description = "The ARN of the role that plans."
  value       = aws_iam_role.plan.arn
}

output "apply_role" {
  description = "The ARN of the role that applies."
  value       = aws_iam_role.apply.arn
}
