# Documents

[Run JayPay locally](../README.md) · [Investigate an alert](alerts.md) · [Find a runbook](runbooks/README.md)

## Trace a transaction

| Question | Start here |
| --- | --- |
| Where did the money go? | [Flow states](flow-states.md) lists the stored evidence, next step and manual options for each state. |
| Which service owns a step? | Follow the [request path](system-reference.md), then check the [service responsibilities](services.md). |
| Can the caller retry? | Check the [HTTP contract](api-contract.md) and [error codes](errors.md). |
| Can an event arrive twice? | Compare [message guarantees](message-guarantees.md) with the [event schemas](events.md). |
| Who changed a record? | Find the route in the [audit coverage table](change-records.md). |

## Verify a change

- Compare [current and target architecture](architecture/README.md) with [known limitations](limitations.md).
- Check [fault coverage](testing.md) and the models for [top-up claims](models/top-up-claim/README.md), [settlement](models/settlement-gate/README.md) and [receivables](models/receivables/README.md).
- [Generate traffic](traffic.md), [measure load](load.md) and [inspect logs, metrics and traces](observability.md).
- Read the [decisions](decisions/README.md), [incident reviews](retrospectives/README.md) and [history through v0.9.0](https://github.com/chrysaor/JayPay/tree/v0.9.0).

## Operate and maintain JayPay

- [Compose ports and accounts](../infra/docker/README.md) · [Helm and GitOps](../deploy/README.md) · [Terraform](../infra/terraform/README.md) · [Persistent data and recovery](cluster-state.md)
- [Contributing](../CONTRIBUTING.md) · [Agent rules](../CLAUDE.md) · [Release history](../CHANGELOG.md) · [Report a vulnerability](../SECURITY.md)
