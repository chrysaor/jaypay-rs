# 0041. Terraform owns the load balancer and the DNS records of the sites

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

The first run on EKS reaches the stack through `kubectl port-forward` over HTTP. The owner delegated `jaypay.niirvana.net` to a Route 53 hosted zone on 2026-12-05, so that the AWS environment gets a domain and HTTPS. The parent domain stays where it is.

The gateway has one listener for each site, on its own port, and each listener serves the pages, the API and the realm of its site. Its Service has the type `ClusterIP` in the namespace of Envoy Gateway, which the Argo CD project of an environment cannot change. The environment is created for a trial and destroyed after it.

## Options

- Terraform creates the load balancer, the certificate and the DNS records, and the gateway publishes its listeners on fixed node ports.
- AWS Load Balancer Controller and external-dns in the cluster create them from what Kubernetes declares.
- A Service of the type `LoadBalancer` with annotations, which the cloud controller of AWS turns into a Network Load Balancer, and external-dns for the records.

## Decision

The owner picked the first option on 2026-12-05: Terraform creates them, in `infra/terraform/modules/sites`.

- Nothing new runs in the cluster, and the cluster holds no right to create a load balancer or to change a DNS record.
- `terraform destroy` removes all of it. A load balancer that a controller created stays when the cluster is destroyed before it, costs money and keeps the network from being deleted.
- The security group of the load balancer limits the sites to the addresses the environment names, the one of the operator during a trial.
- An Application Load Balancer routes by host name, which fits a gateway with one port for each site, so the listeners stay as they are.
- The certificate is one of AWS Certificate Manager. It costs nothing, AWS renews it, and its key never leaves AWS.

## What we gave up

- A new site or a changed port is a change in Terraform and in the chart. The two are tied by the node ports.
- The load balancer sends to the nodes, and kube-proxy passes a request on to a pod, which may be on another node. A controller in the cluster would register the pods themselves.
- Behind the load balancer the traffic is plain HTTP inside the network.
- The way most EKS clusters do it, which is the second option.

## When to decide again

- When the sites change often, or teams add sites of their own.
- When the traffic is large enough for the extra hop through a node to matter.
- When a rule asks for encryption between the load balancer and the pods.

## Links

- Issue [#188](https://github.com/chrysaor/jaypay-rs/issues/188)
- [Application Load Balancers](https://docs.aws.amazon.com/elasticloadbalancing/latest/application/introduction.html)
- [Envoy Gateway, customize EnvoyProxy](https://gateway.envoyproxy.io/docs/tasks/operations/customize-envoyproxy/)
