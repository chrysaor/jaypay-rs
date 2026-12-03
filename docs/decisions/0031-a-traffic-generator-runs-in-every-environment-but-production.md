# 0031. A traffic generator runs in every environment but production

## Release

0.12.0 (unreleased)

## Status

accepted

## Context

A deployed stack is quiet unless somebody clicks through the sites, so its dashboards, logs, traces and the event flow of the admin console stay nearly empty. `make seed` fills a stack once and stops. The owner wants a bot that keeps causing top-ups, remittances and payments, to watch data and logs build up after a deployment. [#117](https://github.com/chrysaor/jaypay-rs/issues/117) left open where it runs, what it is written in, how it signs in and how fast it goes.

## Options

- Where it runs: a Deployment in the chart of an environment, a CronJob, or a script on the operator's machine.
- What it is written in: a Rust binary in `backend/`, or Python next to `scripts/seed.py`.
- How it signs in: members of its own, or the members of the seed.

## Decision

The owner decided on 2026-12-03.

- It is a Deployment of an environment, switched on and off by the values of the environment, and not in production. `deploy/envs/development` and `deploy/envs/staging` have the workload `traffic-generator`, and `replicas: 0` stops it.
- It is a Rust binary, `backend/services/traffic-generator`, built and published like a service.
- It signs its own members up and signs in as them. Their password comes from the Secret of the environment, the key `SEED_CUSTOMER_PASSWORD`. The staff operator account makes its merchant corporate, decision [0028](0028-the-staff-makes-a-member-corporate.md).
- The rate is a value of the environment, `TRAFFIC_INTERVAL_SECONDS`, one request every 10 seconds, and changing it takes no new image.
- It tops up through the bank, as the customer site does since [#113](https://github.com/chrysaor/jaypay-rs/issues/113).

What follows from that in this repository:

- Compose runs it too, because the gate requires `deploy/envs/development` and `compose.yaml` to run the same workloads.
- It goes through the gateway, so the Service of the Envoy proxies of an environment has a fixed name, `gateway-<namespace>` in `envoy-gateway-system`. Envoy Gateway gave it a generated name before.
- The pages of Keycloak name the address of the site as a browser sees it, `http://localhost:8090`. The generator sends those requests to the gateway inside the cluster instead.

## What we gave up

- The local stack is never quiet: the smoke test and a person at the site share it with three members that keep moving money. They live at the address `Traffic`, so the sums of other addresses do not change.
- Its requests come from one address and count against the rate limits of the customer site together.
- Its rows are never removed. At the default rate it makes about 8,600 requests a day.

## When to decide again

When an environment is reached at an address other than `http://localhost:8090`, or when the tables it fills need a limit.

## Links

- Issue [#117](https://github.com/chrysaor/jaypay-rs/issues/117)
- Decision [0028](0028-the-staff-makes-a-member-corporate.md)
