# 0197. Dev payment Pods have a separate metrics job

## Release

0.21.0

## Status

open

## Context

A scrape through the payment Service can land on a different Pod each time. The resulting counters cannot describe each replica during a rollout. The existing Service target also provides a persistent target for the outage alert when no ready Pods remain.

## Options

- Discover each Pod through the Kubernetes API with a dedicated Role.
- Discover the ready Dev payment Pods through headless Service DNS and keep the existing Service target.

## Decision

Add a separate `jaypay-rollout` scrape job for Dev payments. Keep the HTTP histogram under `rollout_http_server_requests_seconds_*` to isolate it from existing queries. Preserve the Service target used by `ServiceDown`. Include the rendered configuration and rules in the checksum so each change restarts Prometheus.

Rehearse the 99.9% HTTP 5xx objective using the paired burn windows derived from a 28-day budget. The rules record signals for inspection. The existing retention is three days.

## What we gave up

DNS identifies ready endpoints by IP. It cannot attest a release revision or reveal a replica that never appeared in DNS. Gaps require independent observation. HTTP response counts cover the responses the service recorded. Missing attempts and financial outcomes need their own data.

## When to decide again

Review discovery coverage, revision attribution and retention before using these signals to authorize a rollout or notify an on-call responder.

## Links

- [#788](https://github.com/chrysaor/jaypay-rs/issues/788)
- [Observability](../../../observability.md)
