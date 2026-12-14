# Documents

Every document of JayPay and the question it answers. The [README](../README.md) is the short way in.

| Document | What it answers |
| --- | --- |
| [architecture/](architecture/README.md) | Eight views of the architecture: what exists, how well it is shown, the target, the history by release and the next steps |
| [system-reference.md](system-reference.md) | The request path, the calls, messaging, storage, the components and what every service shares |
| [services.md](services.md) | A profile of each service and site: what it is responsible for, its data, calls and configuration, what it guarantees and what happens when something fails |
| [api-contract.md](api-contract.md) | Every HTTP endpoint, with the fields of its requests and responses |
| [errors.md](errors.md) | Every error code: its status, what it means and what the caller does |
| [testing.md](testing.md) | Which fault each test covers, and what no test covers yet |
| [observability.md](observability.md) | Logs, traces and metrics: what a service writes, how the stack collects it and how to raise a log level |
| [runbooks/](runbooks/README.md) | What an operator does: settlement, the payout stop, the reconciliation of each merchant, the refund controls and the approval by amount |
| [traffic.md](traffic.md) | The traffic generator, and `make traffic` with its check of the money |
| [load.md](load.md) | `make load`, and how many top-ups, payments and remittances a second the stack completes |
| [events.md](events.md) | The envelope of an event, the events, and what a producer may change |
| [limitations.md](limitations.md) | What JayPay does not do or protect |
| [change-records.md](change-records.md) | Every route that changes data, whether it records who made the change, and why not when it does not |
| [alerts.md](alerts.md) | Every alert: its severity, what it means and what to do, and how Alertmanager delivers it to Slack and Discord |
| [flow-states.md](flow-states.md) | Every state of every money flow: which row holds it, what moves it on, which alert and page show it, and what is missing |
| [cluster-state.md](cluster-state.md) | Every volume of the cluster: what is in it, what is lost with it, whether it can be built again and what protects it |
| [decisions/](decisions/README.md), [retrospectives/](retrospectives/README.md) | Why things are the way they are, and what went wrong |
| [infra/docker/README.md](../infra/docker/README.md) | The Compose stack: addresses, staff accounts, environment keys |
| [deploy/README.md](../deploy/README.md) | The Helm charts, the gateway, the network policy, the local cluster and GitOps |
| [infra/terraform/README.md](../infra/terraform/README.md) | The Terraform modules, the state bucket and their checks |
| [CONTRIBUTING.md](../CONTRIBUTING.md), [CLAUDE.md](../CLAUDE.md) | Commands, branches, the steps for a change and a release, and the rules that coding agents follow |
| [CHANGELOG.md](../CHANGELOG.md) | What each release changed |
| [SECURITY.md](../SECURITY.md) | How to report a vulnerability, and the automated checks |
| [The earlier repository at v0.9.0](https://github.com/chrysaor/JayPay/tree/v0.9.0) | The decisions and retrospectives from before this repository, under `docs/` |
