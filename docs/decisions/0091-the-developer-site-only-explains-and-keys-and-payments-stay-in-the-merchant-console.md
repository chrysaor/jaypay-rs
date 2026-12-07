# 0091. The developer site only explains, and keys and payments stay in the merchant console

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

Step 4 of #201 is "The developer site: documentation, keys, payments", on `developers.<zone>`. Since the issue was written, #285 gave the customer site a merchant console, decision [0078](0078-the-merchant-console-reads-its-statistics-from-the-query-of-its-summary.md): a corporate member signs in there and creates and revokes its API keys, reads who changed them, and sees its payments, refunds, webhooks and statement. The gateway routes those endpoints on the customer site only, for the signed-in member.

The owner set the rules of a key for the step: it is shown once and only its hash is stored, no screen, log or record holds it, and its creation and revocation are recorded with who did it and when. The instructions for the step asked not to build a function twice and to judge where it belongs.

## Options

1. The developer site gets its own sign-in, key screen and payment screen. It needs a client in the realm `customer`, token checks and API routes on a new listener of the gateway, and a second screen that shows a key once.
2. The developer site holds the documentation and links to the merchant console for keys and payments.

## Decision

Option 2. The agent that built the step chose it, and the owner has not reviewed the choice.

- `frontend/apps/developers` is static documentation: the four steps of a payment, API keys, checkout sessions, webhooks, errors and the SDK. It has no sign-in, calls no API and holds no key.
- Its page Your keys and payments links to `/merchant/api-keys`, `/merchant/payments`, `/merchant/refunds`, `/merchant/webhooks` and `/merchant/statement` of the customer site: `app.<zone>` when the site is served as `developers.<zone>`, http://localhost:8090 otherwise.
- The listener `developers` of the gateway, port 8099, routes everything to `frontend-developers` and reaches no service and no realm.
- A test of the app fails when a field, a status, an error code, a scope or an event on its pages differs from `docs/api-contract.md` or from the source of payment-service, and the SDK page shows the example files that the tests of `@jaypay/checkout` run.
- The admin console lists the keys of a merchant without the keys and revokes one with a reason. It creates none, so no member of staff ever sees a key.

## What we gave up

- A merchant that reads the documentation changes site to create a key, and signs in there.
- The developer site shows no example with the merchant's own key filled in, and no log of the merchant's requests.
- The address of the console is derived from the host name of the site. A deployment whose customer site is not `app.<zone>` needs a change of `src/console.ts`.

## When to decide again

- When the owner wants the keys and the payments on `developers.<zone>` itself.
- When the developer site needs something only a signed-in merchant can see, such as a request log or a test mode.

## Links

- [#201](https://github.com/chrysaor/jaypay-rs/issues/201)
- [#285](https://github.com/chrysaor/jaypay-rs/issues/285)
- [0078](0078-the-merchant-console-reads-its-statistics-from-the-query-of-its-summary.md)
- [0069](0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md)
