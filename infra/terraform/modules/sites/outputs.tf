output "addresses" {
  value = { for key, host in local.hosts : key => "https://${host}" }
}

output "node_ports" {
  value = { for key, site in var.sites : key => site.node_port }
}
