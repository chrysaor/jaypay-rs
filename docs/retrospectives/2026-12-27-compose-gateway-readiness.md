# A healthy Compose gateway returned 500 on the rehearsal route

## What happened

In the isolated [identity rehearsal](../runbooks/compose-identity.md), the gateway passed its readiness check but a request to a test receiver returned 500. No real payment service or bank took part.

## Cause

The controller accepted the gateway resources but rejected the Lua policy. The pinned version reads the allowed paths from the linked EnvoyProxy. Setting them on the controller left the policy invalid. Once the request reached the receiver, its TLS client treated the issuer certificate as self-signed because the certificate authority and the server had the same subject name.

## Fix

Keep the default gateway unchanged. Link an EnvoyProxy only in the rehearsal and allow strict validation to read the gateway token directory alone. Give the local certificate authority its own name and test with fresh volumes.

## Why the checks missed it

Chart rendering checked the routes. The health endpoint checked process readiness. Neither made a request through a service route. The Rust client also accepted the original certificate chain.

## What changed so it is caught next time

The chart check compares the policy targets to the service backends and checks the strict path list. A self-test changes the validation mode and expects rejection. The isolated request must also reach a receiver that verifies the intended audience, signature and expiry over a trusted discovery connection. The receiver returned 204 on five successive requests and after issuer restart.
