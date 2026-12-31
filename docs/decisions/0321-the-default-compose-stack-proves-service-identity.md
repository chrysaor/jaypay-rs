# 0321. The default Compose stack proves service identity

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

[0269](0269-rehearse-proven-service-identity-in-compose.md) added a local issuer and kept it behind an overlay that a second project, `jaypay-proven`, started. The stack of `make up` went on taking the name a caller gave. Two things changed since. banking-service and money-service give the rights over a payout account, a payout attempt and a payout movement only to a caller whose name is proven, so the stack of `make up` could not pay a merchant by batch at all, and the cutover of the payout sender ([#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)) needs it to. And the rehearsal of the payouts ran a whole stack on the overlay, with the gateway, two instances of three services and the refusals.

## Options

- Let a service take the declared name of a caller for those rights on Compose. The owner refused it: the rule that money moves only on a proven name would then have an exception in the code that decides it.
- Keep the overlay and make `make up` generate and apply it. Every tool and page that runs `docker compose -f infra/docker/compose.yaml` would then start another stack than `make up`, with services that refuse each other or with none of the volumes.
- Write the issuer, its volumes and `SERVICE_IDENTITY: proven` into `compose.yaml` itself, and keep the audience plan as a file that a check compares with the destinations `compose.yaml` names.

## Decision

The third. `infra/docker/compose.yaml` sets `SERVICE_IDENTITY: proven` for every service, every job process and the traffic generator, starts `compose-identity` before them, and gives the gateway and each workload a volume of its own with its tokens. The gateway configuration that `make gateway-config` writes always carries the token policy, and the chart value `composeIdentity` is gone. shop-server stays `declared`, as in `deploy/envs`: it is a company outside JayPay.

This replaces two sentences of 0269: "Prepare an opt-in overlay for a separate local Compose project" and "The default Compose entry point continues to use declared identity". The overlay, the project `jaypay-proven`, `make compose-identity-config`, `make compose-identity-smoke`, `make compose-identity-traffic` and the option `--compose-identity` of the smoke and the traffic are deleted. The issuer, the guard, the short-lived tokens for one receiver and the volume per workload of 0269 stay as they are.

- `infra/docker/compose-identity/plan.json` names what each workload may ask a token for. `make verify STEPS=charts` derives it from the `SERVICE_*_URL` of `compose.yaml` and fails when the file differs, when a service or job is `declared`, when a workload mounts the volume of another or starts before the issuer, and when the mode differs from `deploy/envs/local`. `make identity-plan` writes the file.
- A direct call, which the smoke, the traffic and an operator make, goes through `scripts/stack/compose_probe.py` and carries the token of the gateway for banking-service, money-service or wallet-service. `make smoke` checks on every run that a call without a token, a name without a token and the token of the gateway under another name are refused.
- The authority is replaced by removing the identity volumes of the project, which hold no data of a service, and no longer by a fresh project.
- An existing stack gains the issuer and the identity volumes at the next `make up`, and goes back by starting the earlier commit.

## What we gave up

- A plain curl container in the Compose network no longer reaches a service port. The pages and tools that did so use the probe.
- The stack has one more container, 64 MiB of memory limit and sixteen small volumes, and no service starts before the issuer is healthy. When the issuer stays down for more than ten minutes, every call between services is refused until it is back.
- The local stack trusts the Docker host: whoever reaches the Docker socket reads the signing key and calls as the gateway. Compose has no node identity to bind a token to, as the kubelet has.
- The first `make up` and the Smoke run of CI build one more image.

## When to decide again

When a workload needs the token of another caller than the gateway for a direct call, or when the stack has to start without the issuer, for example with only a part of the workloads. 0269 asked for live evidence of gateway and direct calls, refusals, renewal after a restart and rollback before the whole stack is switched: the first three are steps of `make smoke`, and the restart of the issuer, the renewal after ten minutes and the return to the earlier commit are run on a stack and recorded in the pull request before it merges.

## Links

- [Issue #1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [Decision 0269](0269-rehearse-proven-service-identity-in-compose.md)
- [Service identity in Compose](../runbooks/compose-identity.md)
- [Service identity](../../SECURITY.md#service-identity)
