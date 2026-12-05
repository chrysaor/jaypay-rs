# 0044. A merchant takes a payment through a checkout session, an API key and a redirect to JayPay

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

A member pays a merchant only inside the customer site, and types the amount. A merchant has no way to ask for a payment of an order from its own site: no API key, no payment the merchant defines, no way to read the result. The owner asked on 2026-12-06 for a shop site, an SDK and a developer site, joined so that a JayPay member pays on the shop. [The report](https://claude.ai/artifact/Nb7tnD1QC3bLE9cB3NLyo5) of that day names five things to decide, with the options of each, and issue [#201](https://github.com/chrysaor/jaypay-rs/issues/201) records the choices.

## Options

1. Where the member approves: a screen of JayPay reached by a redirect, a frame or a popup inside the page of the shop, or the page of the shop itself.
2. How the server of a merchant proves itself: an API key, or the client credentials of Keycloak.
3. How the shop learns the result: its server asks for the session after the member returns, or JayPay calls a webhook of the shop.
4. Where the sessions and the keys live: payment-service, or a new service.
5. Where the screens and the SDK live. The report named one place for each and no alternative.

## Decision

The owner took every recommendation of the report on 2026-12-06. The reasons below are those of the report.

1. The member approves on a screen of JayPay, reached by a redirect. Not in a frame of the shop. The member sees an address of JayPay and the shop never receives the sign-in, and it takes one more screen in the customer site, where a frame needs the frame rules of the CSP and the cookie policy opened. A frame can be added on top of it later.
2. The server of a merchant proves itself with an API key. JayPay stores its hash and shows the key once. The merchant puts one key in a header, where client credentials make it fetch a token and fetch it again when it expires. The key is long and random, so SHA-256 is enough, and its first characters are stored apart for the list. payment-service compares the key, and the gateway checks no token on those paths.
3. The shop reads the result by asking for the session from its server after the member returns. A webhook comes after that. Asking is one endpoint here and one call for the shop, and a webhook needs a signature, retries, a record of what was sent and an address the shop registers. The shop does not trust the address the member returns to, because anyone can type it.
4. The checkout session and the keys live in payment-service. The session and its payment are in one database, where a new service needs a saga over two, and no workload is added.
5. The checkout screen is in the customer site, which has the sign-in of the member. The shop is `shop.<zone>` with a small server that holds the key, because the key must stay on a server. The developer site is `developers.<zone>`, and the SDK is a package of this repository.

Only the server of the merchant sets the amount: the browser carries the id of the session and nothing else.

The work is five steps, one pull request each: the keys and the sessions in payment-service, the checkout screen and the routes of the gateway, the SDK and the demo shop, the developer site, and the webhooks. `docs/services.md` describes the first under payment-service. There a session stores no status of its own and reads it from the payment that carries its id, so the two cannot differ.

## What we gave up

- The member leaves the shop for a moment, where a frame keeps the member on its page.
- A key that leaks works until it is revoked, where a token of client credentials expires after minutes. A merchant that loses its key cannot read it again and creates another.
- A merchant needs a server. A static site cannot take a payment.
- Until the webhook, the shop does not learn the result when the member closes the window after approving. It has to ask later.
- payment-service grows: it answers for the keys and for the payments, and the part a merchant calls cannot be deployed or scaled apart.
- Refunds and partial cancellation are out of scope.

## When to decide again

- When the calls of merchants grow at another rate than the payments, or another team takes them over, a service of their own fits.
- When a shop needs the member to stay on its page, the frame is added on top of the redirect.

## Links

- Issue [#201](https://github.com/chrysaor/jaypay-rs/issues/201)
- [The report with the options](https://claude.ai/artifact/Nb7tnD1QC3bLE9cB3NLyo5)
