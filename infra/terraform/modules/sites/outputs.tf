output "addresses" {
  description = "The HTTPS address of each site, by its key in `sites`."
  value       = { for key, host in local.hosts : key => "https://${host}" }
}

output "node_ports" {
  description = "The node port of each site, by its key in `sites`."
  value       = { for key, site in var.sites : key => site.node_port }
}
