# network

A VPC over two to four availability zones with public and private subnets and a NAT gateway in each zone.

## What it creates

A VPC, `10.0.0.0/16` unless `cidr` says otherwise, over the availability zones in `zones`:

- a public and a private subnet in each zone, each a sixteenth of the network, the public ones from the lower half and the private ones from the upper half
- one internet gateway, and in each zone a NAT gateway with its address in the public subnet and a route table for the private subnet, so a private subnet leaves through the gateway of its own zone. A zone that fails takes only its own way out, see decision [0102](../../../../docs/decisions/archive/0.16.0/0102-a-nat-gateway-in-each-zone.md)
- no subnet gives an instance a public address
- the default security group without a rule
- a flow log of all traffic in a log group of the module, `/aws/vpc/<name>/flow`, kept for `log_retention_days`, 7, and encrypted with a KMS key that only CloudWatch Logs uses for that group. The role `<name>-flow-log` writes it
- the tags by which the cluster named in `cluster` finds the subnets for its load balancers

## What it does not create

- It has no setting for a single NAT gateway. Each zone pays for its own gateway and its address by the hour.
- It creates no security group for a workload. It only closes the default one.
- It creates no VPC endpoint, so the private subnets reach AWS through the NAT gateways.

## Example

From [examples/environment](../../examples/environment/main.tf):

```hcl
module "network" {
  source = "../../modules/network"

  name    = "jaypay-dev"
  cluster = "jaypay-dev"
  zones   = ["ap-northeast-1a", "ap-northeast-1c"]
}
```

The NAT gateways, their addresses, their traffic and the flow log cost money while the network exists, see [A first run and its end](../../README.md#a-first-run-and-its-end).

<!-- BEGIN_TF_DOCS -->
## Inputs

| Name | Description | Type | Default | Required |
| ---- | ----------- | ---- | ------- | :------: |
| name | The name of the VPC. The names of its subnets, gateways, route tables, flow log role and log group hold it. | `string` | n/a | yes |
| cidr | The IPv4 block of the VPC, /20 or larger. Each subnet takes a sixteenth of it. | `string` | `"10.0.0.0/16"` | no |
| zones | The two to four availability zones. Each gets a public subnet, a private subnet and a NAT gateway. | `list(string)` | n/a | yes |
| cluster | The name of the EKS cluster. Every subnet carries the tag `kubernetes.io/cluster/<cluster>`, by which the cluster finds the subnets for its load balancers. | `string` | n/a | yes |
| log\_retention\_days | The number of days the log group keeps the flow log. | `number` | `7` | no |

## Outputs

| Name | Description |
| ---- | ----------- |
| id | The id of the VPC. |
| cidr | The IPv4 block of the VPC. |
| public\_subnets | The ids of the public subnets, in the order of `zones`. |
| private\_subnets | The ids of the private subnets, in the order of `zones`. |
<!-- END_TF_DOCS -->
