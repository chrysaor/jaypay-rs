# sites

A certificate, a load balancer and the DNS records that put the sites of one environment on a domain over HTTPS, decision [0041](../../../../docs/decisions/archive/0001-0050/0041-terraform-owns-the-load-balancer-and-the-dns-records-of-the-sites.md).

## What it creates

- one certificate of AWS Certificate Manager that names `<host>.<zone>` of every site in `sites`, validated through records in the zone. AWS renews it, and its key never leaves AWS
- one Application Load Balancer in the given public subnets. It ends TLS 1.2 and newer on 443, answers 404 to a host that is no site, and sends port 80 to HTTPS
- `allowed` lists the address blocks that reach the load balancer. The environment of a trial names the address of its operator, and `0.0.0.0/0` opens the sites to everyone
- each host goes to the node port of its site on the nodes in `nodes.autoscaling_group`, and the security group of the nodes accepts those ports only from the load balancer. The gateway of the environment publishes its listeners on the same ports, see [A domain and HTTPS](../../../../deploy/README.md#a-domain-and-https)
- an alias record for each host

The output `addresses` is the address of each site.

## What it does not create

- `zone` is a public hosted zone of Route 53 that exists, such as a subdomain that its parent delegates. The module looks it up and never creates or deletes it, because a new zone has other name servers and the delegation would have to be made again.
- Nothing in the cluster creates a load balancer or a record, so `terraform destroy` removes all of it and the cluster holds no right to change them.

## Example

From [examples/environment](../../examples/environment/main.tf). The zone and the address are placeholders.

```hcl
module "sites" {
  source = "../../modules/sites"

  name = "jaypay-dev"
  zone = "jaypay.example.net"

  sites = {
    web        = { host = "app", node_port = 30090 }
    admin      = { host = "admin", node_port = 30091 }
    partner    = { host = "partner", node_port = 30094 }
    settlement = { host = "settlement", node_port = 30097 }
  }

  network = module.network.id
  subnets = module.network.public_subnets
  nodes   = { security_group = module.cluster.security_group, autoscaling_group = module.cluster.node_autoscaling_group }
  allowed = ["203.0.113.7/32"]
}
```

<!-- BEGIN_TF_DOCS -->
## Inputs

| Name | Description | Type | Default | Required |
| ---- | ----------- | ---- | ------- | :------: |
| name | The start of the names of the load balancer, of its security group and of the target group of each site. | `string` | n/a | yes |
| zone | The name of a public hosted zone of Route 53 that exists. The module adds the records of the certificate and of the sites to it. | `string` | n/a | yes |
| sites | The sites. Each names the host it gets under the zone and the node port on which the nodes serve it. | <pre>map(object({<br/>    host      = string<br/>    node_port = number<br/>  }))</pre> | n/a | yes |
| network | The id of the VPC that holds the security group of the load balancer and the target groups. | `string` | n/a | yes |
| subnets | The ids of the public subnets of the load balancer, in at least two availability zones. | `list(string)` | n/a | yes |
| nodes | The security group of the nodes, which gets a rule for each node port, and the Auto Scaling group of the nodes, which is the target of each site. | <pre>object({<br/>    security_group    = string<br/>    autoscaling_group = string<br/>  })</pre> | n/a | yes |
| allowed | The address blocks that reach the load balancer on the ports 443 and 80. | `list(string)` | n/a | yes |

## Outputs

| Name | Description |
| ---- | ----------- |
| addresses | The HTTPS address of each site, by its key in `sites`. |
| node\_ports | The node port of each site, by its key in `sites`. |
<!-- END_TF_DOCS -->
