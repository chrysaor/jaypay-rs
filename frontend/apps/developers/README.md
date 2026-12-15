# frontend-developers

The developer site, a React app that nginx serves as static files: the documentation a merchant reads to take JayPay payments on its own site. The browser reaches it through the [gateway](../../../docs/services.md#gateway), on a listener that reaches no service at all.

## What it does

It explains the four steps of a payment, the API keys, the two endpoints of the checkout sessions, the webhooks and how to verify one, the error codes and the SDK. It has no sign-in, calls no API and holds no key. For the keys, payments, refunds and webhooks of a merchant it links to the merchant console of the customer site, `/merchant`, which is the only place that shows a key. Decision [0093](../../../docs/decisions/archive/0051-0100/0093-the-developer-site-only-explains-and-keys-and-payments-stay-in-the-merchant-console.md).

`src/reference.test.ts` of the app fails when a field, a status, an error code, a scope or an event on its pages differs from `docs/api-contract.md` or from the source of payment-service. [frontend/README.md](../../README.md#developer-site) has the pages.
