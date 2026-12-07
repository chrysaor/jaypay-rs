# The gateway of the cluster answered 500 on every route

## What happened

`make k8s-smoke` failed on 2026-12-07 at its first request: `GET http://localhost:8090/ returned HTTP 500`. Every pod ran and `make k8s-up` had ended with all applications synced and healthy. The access log of Envoy said `response_code_details: direct_response` for every route of the gateway.

## Cause

#305 added the EnvoyExtensionPolicy `gateway-service-token`, a Lua script that adds the service account token of the gateway to a request. Envoy Gateway 1.10 leaves Lua policies off unless `extensionApis.enableLua` is true in its configuration, and `deploy/envoy-gateway/local/envoy-gateway-config.yaml` did not set it. Envoy Gateway marked the policy `Accepted: False` with `Lua: Skipping Lua EnvoyExtensionPolicy as feature is disabled in the Gateway`, and it answers 500 on every route a policy with an error targets, which was the whole gateway.

## Fix

`enableLua: true` in the configuration of Envoy Gateway.

## Why the checks missed it

- The branch of #305 was merged into the integration branch without `make k8s-up`. Its tests render the chart and check the script, and no rendered manifest shows what the controller refuses.
- `make k8s-up` waits for Argo CD to call every application synced and healthy. A policy that Envoy Gateway refuses is synced, and Argo CD has no health check for it.

## What changed so it is caught next time

- `make verify STEPS=charts` fails when a chart renders an EnvoyExtensionPolicy with Lua and a configuration of Envoy Gateway does not set `enableLua: true`. It failed on the branch before the fix.
- `make k8s-up` fails when Envoy Gateway did not accept a policy and prints the message of the policy. `scripts/gateway_policies.py` reads the status, with tests. It listed the three policies on the cluster before the fix.
