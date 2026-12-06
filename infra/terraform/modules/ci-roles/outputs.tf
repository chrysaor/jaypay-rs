output "plan_role" {
  value = aws_iam_role.plan.arn
}

output "apply_role" {
  value = aws_iam_role.apply.arn
}
