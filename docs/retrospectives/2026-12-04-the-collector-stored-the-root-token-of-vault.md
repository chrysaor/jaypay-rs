# The Collector stored the root token that Vault prints at its start

## What happened

[#147](https://github.com/chrysaor/jaypay-rs/pull/147) made the Collector store the logs of the dependency components. Vault runs in dev mode and prints two lines to stdout when it starts, `Unseal Key: ...` and `Root Token: ...`. Both went into `otel.otel_logs`, where the dashboard JayPay logs of Grafana and a query on ClickHouse show them for 72 hours. Before, only somebody who could run `docker logs` or `kubectl logs` read them. The read of the 0.12.0 changes before the release found it on the day of the merge. No release holds the code.

## Cause

The change collected every line of every component as it was written, and nobody asked what the components write. The decision record listed the volume as the cost and did not mention secrets.

## Fix

The receiver `file_log/components` drops a line that starts with `Unseal Key: ` or `Root Token: ` before it is stored.

A search of the logs of all 24 containers of the Compose stack for the 17 values of `infra/docker/.env` found the root token of Vault and nothing else.

## Why the checks missed it

`scripts/check-collector-logs.py` fed the Collector three harmless component lines. The smoke test only counted the lines of PostgreSQL, Keycloak and Kafka.

## What changed so it is caught next time

- `scripts/check-collector-logs.py` writes the two lines of a starting Vault, with generated values, into every component log it feeds the Collector, on Compose and in the cluster, and fails when one comes out.
- `make smoke` fails when ClickHouse holds a line that starts with either text, after it has seen that the logs of Vault arrive.
- `make verify-selftest` removes the filter and expects the gate to fail.
- Decision 0032 names the cost: a component that prints a secret in another form is stored, and nothing looks for it.

## What an operator does with a stack that ran the code

A stack that ran `develop` between #147 and this fix holds the two lines for up to 72 hours. Vault in dev mode gets a new unseal key at every start and keeps the root token of `VAULT_TOKEN`. Delete the lines with `ALTER TABLE otel.otel_logs DELETE WHERE match(Body, '^(Unseal Key|Root Token): ')`, and change `VAULT_TOKEN` where somebody who must not have it could read the logs.
