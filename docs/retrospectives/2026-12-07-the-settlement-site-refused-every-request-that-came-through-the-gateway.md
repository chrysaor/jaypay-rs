# The settlement site refused every request that came through the gateway

## What happened

The first `make smoke` of a stack that held the settlement site failed on 2026-12-07 with `the payout stop for a settlement viewer in finance returned HTTP 403`. Every request to `/settlement/**` through the gateway got 403, for every role and group. The bug was on the branch of 0.15.0 and never reached `develop`.

## Cause

The gateway copies the claims `realm_access.roles` and `groups` of the token into the headers `X-JayPay-Staff-Roles` and `X-JayPay-Staff-Groups`. Envoy writes a claim that is a list as a JSON list in Base64, so the groups of a member of finance arrive as `WyJmaW5hbmNlIl0=`. payment-service split the header at commas and compared each part with the names of the roles and groups, found none, and answered 403 `VIEW_NOT_OPEN`.

## Fix

payment-service decodes a header value that is a JSON list in Base64, and still reads a list separated by commas. A unit test holds the two header values as they were captured between the gateway and payment-service.

The cause was found on the running stack: the token held the right claims, the access log of the gateway said `via_upstream`, and a capture of the request to payment-service showed the two headers.

## Why the checks missed it

Every test of the settlement site, in payment-service and in the gateway configuration check, wrote the headers itself as plain text with commas. No test sent a token through the gateway, and the issue was merged into the branch without one run of `make smoke`.

The gateway replaces the body of a 403 with a fixed text, so the name `VIEW_NOT_OPEN` did not reach the caller, and payment-service logged nothing for a refusal.

## What changed so it is caught next time

- The unit test `roles_and_groups_that_the_gateway_sends_as_an_encoded_list_open_the_view` fails when the encoded form is not read.
- `make smoke` signs in as staff of each role and reads the site through the gateway. It found this bug, and it runs before a branch that changes the gateway or a route behind it is merged.
- payment-service logs a refusal of the settlement site at WARN with the name of the refusal and the route.

## What an operator does with a cluster that ran the code

Nothing. The code was never released, and the fault refused requests and changed no data.
