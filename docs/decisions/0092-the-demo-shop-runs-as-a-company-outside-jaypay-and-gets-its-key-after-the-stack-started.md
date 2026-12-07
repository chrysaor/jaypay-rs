# 0092. The demo shop runs as a company outside JayPay and gets its key after the stack started

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

#201 decided that the shop is `shop.<zone>` with a small server that holds the API key, and that the server of a merchant proves itself with that key. The owner added that only the server of the shop has the key, that it never reaches a browser, and that the shop confirms a payment by reading the session from its server.

Two things were left to the step that put the shop into the stack. An API key exists only after a merchant of that stack created it, and JayPay stores its hash, so no key can be written into `.env` before the first start. And shop-server is built and deployed like a service of JayPay, while it stands for a company that is none.

## Options

For the key:

1. shop-server refuses to start without a key, as the first version did. Then `make up` cannot wait for a healthy stack.
2. A fixed key is seeded into the database. Then a key lives in the repository or in `.env` before anyone created it, which the rules of a key forbid.
3. shop-server starts without a key and opens no checkout until it has one, and a command creates the key as the merchant.

For the way shop-server reaches JayPay:

1. It calls payment-service inside the network, with a service token.
2. It calls the customer site of the gateway with its API key, like a server on the internet.

## Decision

The agent that built the step chose the third option for the key and the second for the calls. The owner has not reviewed those two choices. The owner decided on 2026-12-07 that production runs no demo shop.

- Without `JAYPAY_API_KEY`, or with an empty one, shop-server starts, warns, and answers every new order 502 `CHECKOUT_NOT_OPENED` without asking JayPay. A key that a header cannot carry still stops the start.
- Compose passes `SHOP_JAYPAY_API_KEY` of `.env`, which is empty in `.env.example`. `make shop-key` runs `scripts/shop_key.py`: it signs up the merchant `third-shelf@example.com`, creates a key with the scope `CHECKOUT` through the customer site, writes it to `.env` without printing it, starts shop-server again, and then revokes every other valid key of that merchant. So each run replaces the key without a gap, the way a merchant does. `make e2e` runs the same steps first.
- In a cluster the key is the key `SHOP_JAYPAY_API_KEY` of the Secret `jaypay`. Nothing creates it there: a person creates the key in the merchant console and stores it.
- shop-server calls `/api/payment/checkout/sessions` on the listener of the customer site. It is no caller in `callers.json`, no NetworkPolicy lets it reach a service, and it runs with `SERVICE_IDENTITY: declared` in every environment, because it holds no service token and its callers are browsers. Prometheus does not scrape it.
- The listener `shop` of the gateway, port 8098, sends `/api/` to shop-server, at most 60 requests a minute from one address in a cluster, and the rest to `frontend-shop`. It reaches no JayPay service and no realm.
- `frontend-shop` and `shop-server` run in Compose and in local and dev, with 64 MiB each. Prod has neither: `shopSite.enabled: false` in its `gateway.yaml` leaves out the listener `shop`, its routes and its backends, no NetworkPolicy names the two, and its Secret needs no `SHOP_JAYPAY_API_KEY`. `scripts/check-deploy.py` fails when prod renders a part of the shop.
- `frontend-developers` runs in Compose and in local, dev and prod, with 64 MiB.

## What we gave up

- A new stack takes no payment on the shop until someone runs `make shop-key`. After the database of payment-service was emptied, the key in `.env` is refused until the command runs again.
- `make k8s-up` copies `.env` into the Secret, so the local cluster starts with the key of the Compose stack, which its payment-service does not know. No command creates a key in a cluster.
- The Secret `jaypay` of local and dev needs the key `SHOP_JAYPAY_API_KEY`, even empty, or the pods of shop-server do not start.
- The metrics of shop-server are in no dashboard and no alert.
- The Terraform module `sites` still names four sites, so an environment on AWS has no `shop.<zone>` and no `developers.<zone>` yet.
- Prod differs from dev by two workloads and a listener, so a payment on a shop is tried in dev and not in prod.

## When to decide again

- When the shop should take payments right after `make up`, or in a cluster without a person.
- When production needs a shop to check a payment end to end after a release.
- When the sites get their addresses on AWS.

## Links

- [#201](https://github.com/chrysaor/jaypay-rs/issues/201)
- [0076](0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md)
- [0091](0091-the-developer-site-only-explains-and-keys-and-payments-stay-in-the-merchant-console.md)
