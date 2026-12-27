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

## Replace the authority

Stop the old issuer using the command above. Repeat the issuer-only rehearsal with a fresh project name, such as `jaypay-proven-next`, in each `-p` argument. The fresh project gets new identity volumes and independent trust material. Retain the old volumes and application data. Resume the old issuer with its original project and files if the replacement fails.

See [decision 0269](../decisions/0269-rehearse-proven-service-identity-in-compose.md).
