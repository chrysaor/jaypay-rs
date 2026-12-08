# cluster

An EKS cluster with one managed node group.

## What it creates

An EKS cluster in the subnets it is given, which are the private ones of the [network](../network/README.md):

- the API answers inside the network and, from outside, only to the address blocks in `api_access`. `0.0.0.0/0` is refused
- access through access entries, not the `aws-auth` ConfigMap. The principal that applies is an administrator, and so is every ARN in `administrators`
- the Kubernetes secrets encrypted with a KMS key of the cluster
- the `vpc-cni` add-on with `enableNetworkPolicy`, because the add-on enforces no NetworkPolicy by default and a cluster then lets every pod reach every other
- the five logs of the control plane, `api`, `audit`, `authenticator`, `controllerManager` and `scheduler`, encrypted with a KMS key that only CloudWatch Logs uses for that group, in a log group of the module, `/aws/eks/<name>/cluster`, kept for `log_retention_days`, 7
- one managed node group with a fixed number of on-demand nodes, whose role may only join the cluster, run the network plugin and pull images
- the add-ons `vpc-cni`, `kube-proxy`, `coredns`, `eks-pod-identity-agent` and `aws-ebs-csi-driver`. The volume driver gets its rights through pod identity

The output `security_group` is the security group of the cluster, for a database that only the nodes may reach, and `node_autoscaling_group` the group of the nodes, for a load balancer whose targets they are.

## What it does not create

- The cluster has no default storage class: the environment creates one for `ebs.csi.aws.com` before the charts ask for a volume.
- It creates no network. It takes the subnets it runs in.
- It changes the number of nodes only when `nodes.count` changes. Nothing scales the node group by itself.
- It installs nothing in the cluster but the add-ons above. `make cluster-up` hands the cluster to Argo CD, see [deploy/README.md](../../../../deploy/README.md).
- It creates no load balancer. [sites](../sites/README.md) does.

## Example

From [examples/environment](../../examples/environment/main.tf):

```hcl
module "cluster" {
  source = "../../modules/cluster"

  name               = "jaypay-dev"
  kubernetes_version = "1.36"
  subnets            = module.network.private_subnets
  api_access         = ["203.0.113.7/32"]

  nodes = {
    instance_types = ["t4g.large"]
    ami_type       = "AL2023_ARM_64_STANDARD"
    count          = 2
  }
}
```

The cluster takes about a quarter of an hour to create. What it costs, how to reach it and what to delete before `terraform destroy` are in [A first run and its end](../../README.md#a-first-run-and-its-end).

<!-- BEGIN_TF_DOCS -->
## Inputs

| Name | Description | Type | Default | Required |
| ---- | ----------- | ---- | ------- | :------: |
| name | The name of the EKS cluster and of its node group. The names of its roles and of its log group hold it. | `string` | n/a | yes |
| kubernetes\_version | The Kubernetes minor version of the cluster, such as 1.36. | `string` | n/a | yes |
| subnets | The ids of the subnets of the cluster and its nodes, in at least two availability zones. | `list(string)` | n/a | yes |
| api\_access | The address blocks that reach the API of the cluster from outside the network. `0.0.0.0/0` is refused. | `set(string)` | n/a | yes |
| administrators | The ARNs of the IAM principals that are administrators of the cluster through an access entry, besides the principal that applies. | `set(string)` | `[]` | no |
| nodes | The instance types, the AMI type, the fixed number and the disk size in GiB of the on-demand nodes of the one node group. | <pre>object({<br/>    instance_types = list(string)<br/>    ami_type       = string<br/>    count          = number<br/>    disk_gib       = optional(number, 40)<br/>  })</pre> | n/a | yes |
| log\_retention\_days | The number of days the log group keeps the logs of the control plane. | `number` | `7` | no |

## Outputs

| Name | Description |
| ---- | ----------- |
| name | The name of the cluster. |
| endpoint | The address of the API of the cluster. |
| security\_group | The id of the security group of the cluster, for a database that only the nodes may reach. |
| node\_role | The ARN of the IAM role of the nodes. |
| node\_autoscaling\_group | The name of the Auto Scaling group of the nodes, for a load balancer whose targets they are. |
<!-- END_TF_DOCS -->
