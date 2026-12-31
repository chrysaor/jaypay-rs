# Rehearse service identity in Compose

Run `make compose-identity-config` from the repository root. It renders the base Compose file with `infra/docker/.env.example`, validates the combined configuration, and writes `build/compose-identity.json` and public files for the audience plan, gateway routes and controller under `build/`. It runs the pinned Helm image without network access and starts no Compose services. It generates no credentials.

The default Compose project uses declared service names. The overlay selects proven identity in a separate local project and gives each workload read-only access to its own credentials. The issuer creates and renews credentials and keeps its signing and TLS material in a separate volume. Treat Docker host and volume access as issuer access. Keep runtime credentials and application data out of evidence.

## Start and stop the isolated issuer

Run these commands from the repository root with the generated overlay. The startup command selects only the issuer, which publishes no host port.

```sh
docker compose --env-file infra/docker/.env.example -p jaypay-proven -f infra/docker/compose.yaml -f build/compose-identity.json up -d --build --wait --wait-timeout 90 compose-identity
docker compose --env-file infra/docker/.env.example -p jaypay-proven -f infra/docker/compose.yaml -f build/compose-identity.json ps compose-identity
docker compose --env-file infra/docker/.env.example -p jaypay-proven -f infra/docker/compose.yaml -f build/compose-identity.json stop compose-identity
```

A healthy issuer confirms local credential publication and HTTPS readiness. Verify live gateway and service calls separately before a full-stack rollout.

## Check the full local project

Use a disposable Docker environment with the usual local ports free. Finish the [local image build](../../CONTRIBUTING.md) for this checkout first. Use Python 3.12 or later, Docker with volume subpath support and the repository's pinned curl image. Stop any other JayPay stack before starting this one. The local log collector reads Docker container logs on its host.

Run `make compose-identity-config` before the first start and after changing the chart or the service destinations. Use a fresh project for this exercise. Check for existing volumes before generating the environment file. If any data volumes already exist, recover the matching environment file before starting. Keep the file private and retain it while the volumes exist. Never copy a production environment into this project.

```sh
docker volume ls --filter label=com.docker.compose.project=jaypay-proven
```

On the first start with no existing data volumes, generate new local credentials. Skip this step on restart.

```sh
python3 scripts/stack/init-env.py build/compose-identity.env
```

Run the following commands from the repository root. The smoke test creates synthetic users and payments, restarts the project Vault and replaces its site containers. Traffic runs against the local mock bank. Use a clean shell. Exported variables take precedence over the environment file, so unset all keys named in that file, including both alert webhook URLs. Keep payout switches off.

```sh
docker compose -p jaypay-proven --env-file build/compose-identity.env -f infra/docker/compose.yaml -f build/compose-identity.json build compose-identity otel-collector
docker compose -p jaypay-proven --env-file build/compose-identity.env -f infra/docker/compose.yaml -f build/compose-identity.json up -d --no-build --wait
scripts/stack/wait-for-gateway.sh
make compose-identity-smoke
make compose-identity-traffic TRAFFIC_ARGS="--duration 60 --rate 1"
```

The tools require a local Docker socket. They check the published ports, service identity modes and rejection of a gateway name without a token before starting. Like the local Kubernetes smoke test, direct checks use the gateway identity. Each curl container reads one file for its destination from the gateway volume. The smoke test calls banking, money and wallet directly. Traffic reads the ledger reconciliation from money. Other internal probes carry no proof. Leave all URL and network overrides unset.

Stop only the rehearsal project and retain its volumes. Before going back to the default stack, confirm the rehearsal no longer holds the local ports. The default stack keeps its own credentials and data.

```sh
docker compose -p jaypay-proven --env-file build/compose-identity.env -f infra/docker/compose.yaml -f build/compose-identity.json down
```

## Rehearse the payouts by batch

`make compose-rehearsal` pays merchants by batch in a project of its own, `jaypay-rehearsal`, and removes it at the end. [What it holds](../testing.md#the-rehearsal-of-the-payouts-by-batch-in-compose) is in the test documentation. Finish the [local image build](../../CONTRIBUTING.md) for this checkout first, and stop every other JayPay stack: it publishes the usual local ports.

```sh
make images
make compose-rehearsal
```

- It prepares the overlay of the identities as `build/rehearsal-identity.json`, creates `build/rehearsal.env` with new credentials, and writes the two instances and the switches into `build/rehearsal-shape.json`. Git ignores `build/`. No file of the repository gets a switch, and `infra/docker/.env` is not read.
- It moves the clock of the databases banking, money and payment with the file the Rust tests use, see [decision 0316](../decisions/0316-the-rehearsal-moves-the-clock-of-the-databases-and-approves-its-limits-as-two-logins.md). The databases cannot be used afterwards, which is why the project is not `jaypay-proven`.
- Before it closes the old payouts it lets the old sender pay, and holds a lock on one table of payment-service and on one of money-service for some seconds each, see [decision 0317](../decisions/0317-the-rehearsal-makes-the-states-of-the-old-sender-with-held-locks-and-writes-no-row.md). A run takes about twenty minutes.
- It takes no address. Start it in a shell without `DATABASE_URL`, `KUBECONFIG` and every variable that begins with `PG`, `AWS_` or `SMOKE_`, with Docker on a local socket and without volumes of `jaypay-rehearsal`. Otherwise it stops with `REFUSED` and the reason before it starts anything.
- A step that fails prints what was expected and found, and the last lines of payment-service, money-service, banking-service and remittance-service with the values of `build/rehearsal.env` taken out. The project is removed then too.
- `make compose-rehearsal REHEARSAL_ARGS=--keep` leaves the project running after the end or a failure. Read it, then remove it:

```sh
make compose-rehearsal-down
```

The removal asks Docker for the containers, the network and the volumes with the label of the project, checks the name of each, and removes them one by one. It never prunes.

## Replace the authority

Stop the old issuer using the command above. Repeat the issuer-only rehearsal with a fresh project name, such as `jaypay-proven-next`, in each `-p` argument. The fresh project gets new identity volumes and independent trust material. Retain the old volumes and application data. Resume the old issuer with its original project and files if the replacement fails.

See [decision 0269](../decisions/0269-rehearse-proven-service-identity-in-compose.md).
