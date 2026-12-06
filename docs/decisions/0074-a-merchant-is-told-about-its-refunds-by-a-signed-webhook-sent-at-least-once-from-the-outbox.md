# 0074. A merchant is told about its refunds by a signed webhook sent at least once from the outbox

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

#296 is step 4 of the refunds of #146. It asks for a signed webhook to the merchant for a refund that was created, succeeded, was refused or waits for approval, delivered at least once from the outbox with an event id, retried with a backoff, and a list of the deliveries that failed, and for a statement with a line per refund and the fee given back.

The instructions for the step set the rest: endpoints that a merchant registers, lists and disables, each change recorded with the actor, the time and the reason; `https` only, with one environment switch, off by default, for anything else; no private, loopback or link-local address and no redirect; a signing secret per endpoint made by the server and shown once; HMAC-SHA256 over `<timestamp>.<body>` with a tolerance of five minutes; the previous secret kept valid for a while after a rotation, with both signatures sent; the secret sealed with AES-GCM under a key that comes only from the environment and has no default; no name of an operator and no reference in the payload, and, as the owner decided on 2026-12-07, no member who paid, since a merchant finds a refund by the request id of its own order; only a 2xx answer as success, and a timeout on each request; a slow endpoint that does not hold back the deliveries to other merchants; a row for each delivery, lists of failed deliveries for the merchant and for staff, a resend that records who asked for it, a gauge and an alert; and a new API key scope `WEBHOOK` that leaves the keys issued before as they are. The signature and the retries follow the way widely used in the industry.

## Options

The instructions named each choice, so only one way was built.

## Decision

- The transaction that creates a refund or changes its status publishes an event to `durably_outbox` with the key `merchant-webhook:<merchantId>`: `refund.created` for a new `REQUESTED` refund and for one approved out of `AWAITING_APPROVAL`, `refund.awaiting_approval` for one that waits for approval, and `refund.succeeded` and `refund.refused`. Asking again and a refund to a payer without a wallet publish nothing. The id of the outbox message is the event id, the same in every attempt and every resend.
- The dispatcher of `durably-outbox` turns an event into a row of `webhook_event` and one row of `webhook_delivery` for each `ENABLED` endpoint of the merchant. A delivery is `PENDING` until a 2xx answer makes it `SUCCEEDED`, or until its twelfth attempt fails and makes it `FAILED`. Attempts wait from 30 seconds, doubling, up to an hour.
- A sender takes at most one delivery of each endpoint at a time with a lease, and a delivery whose lease ran out is taken again. The senders run at most eight requests at once, each with a timeout of 10 seconds, so a slow endpoint holds one of the eight for at most that long, and the next delivery of that endpoint waits for its lease while the deliveries to other endpoints go on. A sender that dies after the request but before it records the answer sends the same event again after the lease, so a merchant can receive an event twice and tells the copies apart by `JayPay-Event-Id`.
- The request is a `POST` of JSON with `JayPay-Signature: t=<unix seconds>,v1=<hex>`, where the hex is HMAC-SHA256 of `<t>.<body>` with the signing secret. For 24 hours after a rotation the header carries a second `v1` signed with the previous secret.
- The sender resolves the host itself, refuses to send when any address is not public, connects to the addresses it checked, and follows no redirect. `PAYMENT_WEBHOOK_PRIVATE_ADDRESSES_ALLOWED=true` allows private addresses and `http`, for a local stack and the tests only.
- A signing secret is `whsec_` and 64 hex characters. It is answered once, by the registration or the rotation, and stored sealed with AES-GCM under `PAYMENT_WEBHOOK_ENCRYPTION_KEY`, a nonce for each seal. payment-service refuses to start without the key.
- `webhook_endpoint_change` keeps each registration, disabling and rotation with `changed_by`, `staff`, `member`, `reason_code`, `reason` and `reference`, and `webhook_delivery_action` keeps each resend, both append only. Disabling an endpoint fails its pending deliveries.
- The API key scope `WEBHOOK` lets a key manage the endpoints and the deliveries of its merchant. A key issued before keeps its scopes, and a new key gets `CHECKOUT`, `READ` and `REFUND` unless the request names its scopes.
- `GET /merchants/{merchantId}/statement` lists for a period of at most 31 days a line for each paid payment with its fee and a line for each refund with the fee given back, a sale by the time it was asked for and a refund by the time it succeeded.
- `jaypay_webhook_deliveries_failed` counts the deliveries that failed in the last 24 hours and raises `WebhookDeliveriesFailed`.

## What we gave up

- A merchant may receive an event more than once, and the events of one merchant may arrive out of order when an earlier one waits for a retry.
- An endpoint that keeps failing stays `ENABLED`. Nothing disables it on its own.
- A new `PAYMENT_WEBHOOK_ENCRYPTION_KEY` cannot open the secrets sealed with the old one, so changing the key means rotating the secret of every endpoint.
- The consoles of the merchant and of staff do not show the endpoints, the deliveries or the statement yet.

## When to decide again

- When an endpoint that keeps failing costs the senders enough to need disabling on its own.
- When the key moves to Vault or another store of secrets.
- When the consoles of #35 show the refunds.

## Links

- [#296](https://github.com/chrysaor/jaypay-rs/issues/296)
- [#146](https://github.com/chrysaor/jaypay-rs/issues/146)
- [0073](0073-refunds-are-controlled-for-each-merchant-and-over-the-limit-of-a-day-wait-for-another-operator.md)
