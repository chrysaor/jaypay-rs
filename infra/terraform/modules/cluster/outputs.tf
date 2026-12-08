output "name" {
  description = "The name of the cluster."
  value       = aws_eks_cluster.this.name
}

output "endpoint" {
  description = "The address of the API of the cluster."
  value       = aws_eks_cluster.this.endpoint
}

output "security_group" {
  description = "The id of the security group of the cluster, for a database that only the nodes may reach."
  value       = aws_eks_cluster.this.vpc_config[0].cluster_security_group_id
}

output "node_role" {
  description = "The ARN of the IAM role of the nodes."
  value       = aws_iam_role.node.arn
}

output "node_autoscaling_group" {
  description = "The name of the Auto Scaling group of the nodes, for a load balancer whose targets they are."
  value       = aws_eks_node_group.this.resources[0].autoscaling_groups[0].name
}
