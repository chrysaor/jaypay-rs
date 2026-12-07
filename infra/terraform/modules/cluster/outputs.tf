output "name" {
  value = aws_eks_cluster.this.name
}

output "endpoint" {
  value = aws_eks_cluster.this.endpoint
}

output "security_group" {
  value = aws_eks_cluster.this.vpc_config[0].cluster_security_group_id
}

output "node_role" {
  value = aws_iam_role.node.arn
}

output "node_autoscaling_group" {
  value = aws_eks_node_group.this.resources[0].autoscaling_groups[0].name
}
