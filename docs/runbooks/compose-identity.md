# Service identity in Compose

Every service and job of `infra/docker/compose.yaml` runs with `SERVICE_IDENTITY: proven`, as in a cluster, see [service identity](../../SECURITY.md#service-identity). A call to a service port without a token is refused with 401 `SERVICE_TOKEN_MISSING`, and a name in `X-JayPay-Service` proves nothing. shop-server is the one workload that stays `declared`: it stands for a company outside JayPay, takes no call from a service and calls the gateway with its API key. [Decision 0321](../decisions/0321-the-default-compose-stack-proves-service-identity.md) says why.

## What issues the tokens

The container `compose-identity` stands where the API server of a cluster stands. `make up` builds its image from `backend/libs/compose-identity`, and it has no host port and no Kubernetes deployment.

- It reads `infra/docker/compose-identity/plan.json`, which names for the gateway and for each workload the services it calls. `make verify STEPS=charts` derives the same from the `SERVICE_*_URL` of `compose.yaml` and fails when the file differs, when a service or job is `declared`, when a workload differs from `deploy/envs/local`, or when a workload mounts the volume of another. After adding a workload or a `SERVICE_*_URL`, run `make identity-plan` and commit the file. A new workload also needs its volume `identity-<workload>` in `compose.yaml`, mounted read-only at `/var/run/jaypay` in the workload and at `/run/jaypay/<workload>` in the issuer, and the check names each mount that is missing. A workload that is neither a service nor the jobs of one also needs its name in `known_workload` of the issuer, which the check reads, and its directory in the `compose-identity` stage of `backend/Dockerfile`.
- It writes into the volume of each workload a token for each service it calls, with that service as the audience and a life of 10 minutes, and writes them again every 5 minutes. A workload reads the file before every call, so nothing restarts when a token is renewed.
- It answers the discovery document and the public keys at `https://kubernetes.default.svc` inside the Compose network, which a service reads with the token of its own volume, keeps for 5 minutes and reads again.
- It keeps its signing key and its TLS certificate in the volume `identity-state`. A restart of the container signs with the same key, so every token and every service goes on.

Whoever reaches the Docker socket of the host reads every volume, and with it the signing key. Treat access to the Docker host as access to the issuer.

## Call a service directly

No service port is published on the host. `scripts/stack/compose_probe.py` starts a curl container in the Compose network that mounts one token of the gateway, the one for the service of the URL, and sends it. It reads further curl options from its standard input and prints the body and then the status.

```sh
python3 scripts/stack/compose_probe.py http://money-service:8080/ledger/reconciliation </dev/null
printf 'header = "X-JayPay-Staff: %s"\n' "$USER" | python3 scripts/stack/compose_probe.py http://money-service:8080/ledger/bank-balance/checkpoint
python3 scripts/stack/compose_probe.py --check
```

- The call arrives as the gateway, which may call every route and whose staff and site headers a service accepts. That is the right of the operator of the local stack and of nobody in a cluster.
- It proves itself to banking-service, money-service and wallet-service only, the three that `make smoke` and `make traffic` read directly. Another service answers 401 to it. Reach the others through a site, `http://localhost:8090/api/<service>/` and the like.
- `--check` fails when a service of the running project does not verify its callers or when money-service takes the name of the gateway without a token. `--unproven <url>` sends no token and `--named <service> <url>` sends the token of the gateway under another name. `make smoke` uses both to see 401 `SERVICE_TOKEN_MISSING` and 403 `SERVICE_NAME_MISMATCH`.
- `COMPOSE_PROJECT_NAME` names another project than `jaypay`, and `make traffic TRAFFIC_ARGS="--compose-project <name>"` does so for the traffic.

A plain `docker run --network jaypay_default curlimages/curl ...` and a `docker compose exec` into a container are callers without a token. They reach the management port 9080 of a service, with health and metrics, and are refused on port 8080.

## When the issuer is down

`docker compose -f infra/docker/compose.yaml ps compose-identity` shows it, and its health check fails when it cannot publish the tokens or answer over HTTPS. Compose restarts it when it exits.

- The tokens in the volumes stay valid for 5 to 10 minutes after the last renewal. After that every call between services and from the gateway is refused with 401 `SERVICE_TOKEN_INVALID`, and `service_identity_refusals_total` counts them.
- A service that already read the keys goes on checking tokens with the keys it holds, and logs `the signing keys of the cluster were not read` on each attempt to read them again. A service that starts while the issuer is down holds no keys and answers 503 `SERVICE_KEYS_NOT_READ` until the issuer answers.
- Start it again with `docker compose -f infra/docker/compose.yaml up -d --wait compose-identity`. It writes every token at its start, and no other container needs a restart.
- Two instances of a service, as `--scale` or the rehearsal start them, read the same volume. Each proves the same name, as two pods of one service account do.

## An existing stack

A stack that was started before this change keeps its data: `make up` adds the container `compose-identity` and the volumes named `jaypay_identity-*`, starts every service again with its volume of tokens, and changes no other volume and no key of `infra/docker/.env`. The gateway image has to be the one of this checkout, because the token policy is part of its configuration: run `make images` first.

To go back, check out the earlier commit and run `make images` and `make up`. The services start as `declared` again, `--remove-orphans` removes the container of the issuer, and the `jaypay_identity-*` volumes stay unused. Change records written meanwhile keep `PROVEN` in `service_proof`, see [change records](../change-records.md).

## Rehearse the payouts by batch

`make compose-rehearsal` pays merchants by batch in a project of its own, `jaypay-rehearsal`, and removes it at the end. [What it holds](../testing.md#the-rehearsal-of-the-payouts-by-batch-in-compose) is in the test documentation. Finish the [local image build](../../CONTRIBUTING.md) for this checkout first, and stop every other JayPay stack: it publishes the usual local ports.

```sh
make images
make compose-rehearsal
```

- It creates `build/rehearsal.env` with new credentials and writes the two instances and the switches into `build/rehearsal-shape.json`. The identities are those of `compose.yaml`. Git ignores `build/`. No file of the repository gets a switch, and `infra/docker/.env` is not read.
- It moves the clock of the databases banking, money and payment with the file the Rust tests use, see [decision 0316](../decisions/0316-the-rehearsal-moves-the-clock-of-the-databases-and-approves-its-limits-as-two-logins.md). The databases cannot be used afterwards, which is why the project is not `jaypay`.
- Before it closes the old payouts it lets the old sender pay, and holds a lock on one table of payment-service and on one of money-service for some seconds each, see [decision 0317](../decisions/0317-the-rehearsal-makes-the-states-of-the-old-sender-with-held-locks-and-writes-no-row.md). A run takes about twenty minutes.
- It takes no address. Start it in a shell without `DATABASE_URL`, `KUBECONFIG` and every variable that begins with `PG`, `AWS_` or `SMOKE_`, with Docker on a local socket and without volumes of `jaypay-rehearsal`. Otherwise it stops with `REFUSED` and the reason before it starts anything.
- A step that fails prints what was expected and found, and the last lines of payment-service, money-service, banking-service and remittance-service with the values of `build/rehearsal.env` taken out. The project is removed then too.
- `make compose-rehearsal REHEARSAL_ARGS=--keep` leaves the project running after the end or a failure. Read it, then remove it:

```sh
make compose-rehearsal-down
```

The removal asks Docker for the containers, the network and the volumes with the label of the project, checks the name of each, and removes them one by one. It never prunes.

## Replace the authority

The issuer refuses to start when the volume `identity-state` is empty and a workload volume still holds the certificate of an earlier authority, so that no service trusts two authorities without anyone having decided it. To replace the signing key and the certificate, stop the stack and remove only the identity volumes, then start it again. No volume of a database is named `identity-`.

```sh
make down
docker volume ls --quiet --filter label=com.docker.compose.project=jaypay --filter name=jaypay_identity-
docker volume ls --quiet --filter label=com.docker.compose.project=jaypay --filter name=jaypay_identity- | xargs docker volume rm
make up
```

Read the list the second command prints before the third removes it. Every token of the old authority is refused from then on, and the new ones are written before a service starts.

See [decision 0321](../decisions/0321-the-default-compose-stack-proves-service-identity.md) and, for the rehearsal that came before it, [decision 0269](../decisions/0269-rehearse-proven-service-identity-in-compose.md).
