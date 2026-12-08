output "id" {
  description = "The id of the VPC."
  value       = aws_vpc.this.id
}

output "cidr" {
  description = "The IPv4 block of the VPC."
  value       = aws_vpc.this.cidr_block
}

output "public_subnets" {
  description = "The ids of the public subnets, in the order of `zones`."
  value       = [for zone in var.zones : aws_subnet.public[zone].id]
}

output "private_subnets" {
  description = "The ids of the private subnets, in the order of `zones`."
  value       = [for zone in var.zones : aws_subnet.private[zone].id]
}
