# 0076. A service proves its name with a Kubernetes service account token

## Release

0.15.0

## Status

accepted

## Context

[0069](../0.14.0/0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md) records in `service` the name a caller gives in `X-JayPay-Service`. The owner raised on 2026-12-07 that this name is declared, not proven: a workload that may connect can give the name of another service, and a NetworkPolicy limits who connects to whom without saying who the caller is. [#305](https://github.com/chrysaor/jaypay-rs/issues/305) asks that the owner pick a way to prove the caller, that the receiver also check which services may call a route, that the record of a change keep the proven name, and that only the gateway put the headers that name an operator.

## Options

The issue named four ways:

1. A Kubernetes service account token. The kubelet gives each pod a short-lived token bound to the audience of the service it calls, the shared HTTP client sends it, and the receiver checks its signature, audience and expiry with the keys of the cluster. No new component and no secret to rotate. Compose has no such token.
2. A service mesh with mutual TLS. It also encrypts the traffic, and the application does not read the name of the caller without more setup.
3. Keycloak client credentials. The same on Compose and on Kubernetes, with one secret for each service, and internal calls depend on Keycloak.
4. SPIFFE and SPIRE. The standard for more than one cluster, with two more components to run.

For option 1 the receiver can check a token two ways. A `TokenReview` asks the API server about each token, which also tells whether the pod and the service account still exist, and needs a call to the API server for every request and a ClusterRole that may create reviews. Reading the keys of the cluster from its discovery endpoint and checking each token in the service needs no call per request and no new role, because every service account may read those keys, and it accepts a token of a deleted pod until the token expires.

## Decision

- The owner picked option 1 on 2026-12-07, for 0.15.0, and a service mesh with mutual TLS when card data arrives, [#306](https://github.com/chrysaor/jaypay-rs/issues/306).
- The receiver checks each token with the keys of the cluster, as option 1 describes, and asks the API server only for its issuer and its keys. It keeps them for 5 minutes and reads them again at once, at most every 10 seconds, when a token names a key it does not have, so a new key of the cluster works without a restart and a removed key stops working.
- `SERVICE_IDENTITY` chooses the way for each workload. `deploy/envs/*/service.yaml` sets `proven` and `infra/docker/compose.yaml` sets `declared`, and a service does not start without one of the two. On Compose the name stays the one the caller gives.
- The sender: the service chart mounts a token for each service named by a `SERVICE_*_URL` of the workload, the same values `make network-policy` derives the calls from, with that service as the audience and a life of 10 minutes, at `/var/run/jaypay/service-tokens/<service>`. The HTTP client of `jaypay_common` reads the file of the host it calls before every request, so the token the kubelet renews is sent, and puts it in `X-JayPay-Service-Token`. The gateway mounts one for each service it routes to, and an `EnvoyExtensionPolicy` in Lua removes the header a client sends and puts the token of the service in the path `/api/<service>/`.
- The receiver, on `proven`: a request without a token answers 401 `SERVICE_TOKEN_MISSING`, a token with a wrong signature, issuer or audience, or one that expired, answers 401 `SERVICE_TOKEN_INVALID`, and keys it cannot read answer 503 `SERVICE_KEYS_NOT_READ`. The caller is the service account of the token: one of the namespace of the receiver is the service of that name, and one whose subject starts with `gatewayAccount` of the service chart is the gateway. Any other account answers 403 `CALLER_NOT_ALLOWED`. A request whose `X-JayPay-Service` names another service than the token answers 403 `SERVICE_NAME_MISMATCH`. Nothing falls back to the declared name. Each refusal counts in `service_identity_refusals_total` with the reason.
- The routes a service may call: `backend/libs/common/callers.json` lists for each receiver its routes that other services call and the services that may call each. The gateway may call every route, any other caller only the routes listed for it, and is refused with 403 `CALLER_NOT_ALLOWED`. The `charts` step of `make verify` fails when the services the file lets call a service differ from those the NetworkPolicy of an environment lets reach its `http` port.
- Only the gateway names an operator or a member: a request from another caller with `X-JayPay-Staff`, `X-JayPay-Staff-Roles` or `X-JayPay-Staff-Groups` answers 403 `STAFF_HEADER_NOT_FROM_GATEWAY`, and one with `X-JayPay-Customer-Site` or `X-JayPay-Member-Id` answers 403 `SITE_HEADER_NOT_FROM_GATEWAY`.
- A request that passes carries the proven name in `X-JayPay-Service`, unless the caller is the gateway that named nothing, and `X-JayPay-Service-Proof: PROVEN`. Both modes remove that header from what a caller sends. A `SYSTEM` row of `bank_account_change` and `membership_change` stores in `service_proof` whether its name was `PROVEN`, `DECLARED`, or, for a change the service made on its own, `SELF`, and the histories answer it as `serviceProof`. `merchant_api_key_change` has no `SYSTEM` row and no new column.

## What we gave up

- A token of a deleted pod passes until it expires, at most 10 minutes, because no request asks the API server.
- Compose proves nothing, so a test on Compose and the smoke test there see only declared names. `make k8s-smoke` checks the refusals.
- The gateway is told apart by the prefix of the name Envoy Gateway gives the service account of its proxies, so a change of that name in Envoy Gateway needs a change of `gatewayAccount`.
- Every service checks its own callers, and a service that serves no route to other services still needs a token from the gateway.

## When to decide again

- When card data arrives, [#306](https://github.com/chrysaor/jaypay-rs/issues/306).
- When a service runs in more than one cluster.

## Links

- [#305](https://github.com/chrysaor/jaypay-rs/issues/305)
- [#306](https://github.com/chrysaor/jaypay-rs/issues/306)
- [#292](https://github.com/chrysaor/jaypay-rs/issues/292)
- [0069](../0.14.0/0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md)
