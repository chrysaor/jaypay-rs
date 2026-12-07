# @jaypay/checkout

Takes a JayPay payment on the site of a merchant. The member approves the payment on a screen of JayPay, reached by a redirect, and the server of the merchant reads the result from JayPay.

The package has two entries, so that the code that holds the API key never reaches a browser bundle:

| Entry | Runs in | Exports |
| --- | --- | --- |
| `@jaypay/checkout` | the browser, and anywhere else | `redirectToCheckout`, `checkoutUrl`, `returnedSessionId`, `CheckoutError` |
| `@jaypay/checkout/server` | the server of the merchant, Node 24 or newer | `createSession`, `findSession`, `paidFor`, `webhookIsGenuine`, `sessionSchema`, `JayPayError` |

## Install

The package is a workspace of this repository and is not published. A site in `frontend/` takes it as a dependency:

```json
{ "dependencies": { "@jaypay/checkout": "*" } }
```

Its only dependency is `zod`. It calls JayPay with the `fetch` that Node and the browser bring.

## The four steps

1. The server of the shop opens a checkout session with its API key.
2. The page of the shop sends the member to the checkout screen of JayPay.
3. JayPay sends the member back to the `returnUrl` of the session and adds `sessionId` to its query.
4. The server of the shop reads the session from JayPay and completes the order only when it is paid.

### 1. Open a session on the server

The server reads the key from its environment. The merchant creates the key on the API keys screen of the merchant console, `/merchant/api-keys` of the customer site, which shows it once.

```ts
import { checkoutUrl } from '@jaypay/checkout'
import { createSession, findSession, paidFor, type JayPay } from '@jaypay/checkout/server'

export function jaypayFromEnvironment(): JayPay {
  const apiUrl = process.env.JAYPAY_API_URL
  const apiKey = process.env.JAYPAY_API_KEY
  if (!apiUrl || !apiKey) throw new Error('Set JAYPAY_API_URL and JAYPAY_API_KEY.')
  return { apiUrl, apiKey }
}
```

The server works out the amount from its own prices, never from what the page sent, and answers the page the address of the checkout screen:

```ts
export async function openCheckout(jaypay: JayPay, order: ShopOrder, shopUrl: string, jaypaySite: string) {
  const session = await createSession(jaypay, {
    orderId: order.orderId,
    amount: order.amount,
    orderName: order.orderName,
    returnUrl: `${shopUrl}/orders/return?orderId=${order.orderId}`,
  })
  return {
    sessionId: session.sessionId,
    checkoutUrl: checkoutUrl({ site: jaypaySite, sessionId: session.sessionId }),
  }
}
```

`createSession` answers the same session when it is called again with the same `orderId` and `amount`, so a retry opens nothing twice. The same `orderId` with another amount throws `ORDER_ID_REUSED`. A session whose payment failed is over: open another one with a new `orderId`. A session nobody approved expires after 15 minutes.

### 2. Send the member to the checkout screen

```ts
import { redirectToCheckout, returnedSessionId } from '@jaypay/checkout'

export async function pay(items: { productId: string; quantity: number }[]) {
  const response = await fetch('/api/orders', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ items }),
  })
  const { checkoutUrl } = (await response.json()) as { checkoutUrl: string }
  redirectToCheckout({ checkoutUrl })
}
```

`redirectToCheckout` takes `{ checkoutUrl }`, or `{ site, sessionId }` and builds the address itself. It parses the address and goes only to an `https:` address, or to an `http:` address of `localhost`, `127.0.0.1` or `[::1]` for development. Anything else throws a `CheckoutError` with the code `INVALID_CHECKOUT_URL` or `INVALID_SESSION_ID`, and the browser stays where it is.

### 3. Read the session id after the return

```ts
export async function confirmReturn() {
  const sessionId = returnedSessionId()
  const orderId = new URLSearchParams(window.location.search).get('orderId')
  if (!sessionId || !orderId) return null
  const response = await fetch(`/api/orders/${encodeURIComponent(orderId)}/confirm`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ sessionId }),
  })
  return (await response.json()) as { status: 'PENDING' | 'PAID' | 'FAILED' | 'EXPIRED' }
}
```

`returnedSessionId` reads `sessionId` from the address of the page, or from an address it is given, and answers `null` when it is missing or is not a session id.

### 4. Read the result on the server

```ts
export async function orderIsPaid(jaypay: JayPay, order: ShopOrder & { sessionId: string }, returnedSessionId: string) {
  if (returnedSessionId !== order.sessionId) return false
  const session = await findSession(jaypay, order.sessionId)
  return paidFor(session, order)
}
```

`paidFor` is true only when the session is `PAID` and its `orderId` and `amount` are those of the order.

The session also carries `paymentStatus`, the status of the payment it took: `REQUESTED`, `PAID`, `FAILED` or `SETTLED`, and `null` while it took none. `SETTLED` says that JayPay paid the merchant out for the order, while `status` stays `PAID`. It is text and not a fixed list, so a status that a later release of JayPay adds reaches the shop as it is. `paidFor` does not read it.

## Check a webhook before acting on it

JayPay tells the endpoints a merchant registered about its refunds with a signed `POST`. Nothing is sent yet when a checkout session is paid, so the order is still completed by step 4. `webhookIsGenuine` takes the signing secret of the endpoint, the header `JayPay-Signature` and the body as it arrived, before any parsing, and is true only when one `v1` of the header is the HMAC-SHA256 of the time, a `.` and the body under that secret, and the time is at most 5 minutes from now.

```ts
import { webhookIsGenuine } from '@jaypay/checkout/server'

export type WebhookEvent = { id: string; type: string; createdAt: string; data: unknown }

const seen = new Set<string>()

export function takeWebhook(headers: Record<string, string | undefined>, rawBody: string, handle: (event: WebhookEvent) => void): number {
  const signingSecret = process.env.JAYPAY_WEBHOOK_SIGNING_SECRET
  if (!signingSecret) throw new Error('Set JAYPAY_WEBHOOK_SIGNING_SECRET.')
  if (!webhookIsGenuine({ signingSecret, signature: headers['jaypay-signature'], body: rawBody })) return 400
  const eventId = headers['jaypay-event-id']
  if (!eventId) return 400
  if (seen.has(eventId)) return 200
  handle(JSON.parse(rawBody) as WebhookEvent)
  seen.add(eventId)
  return 200
}
```

An event can arrive more than once, so the receiver keeps `JayPay-Event-Id` and answers 200 without acting for an id it has handled. The `Set` above forgets at a restart: a real receiver keeps the ids in its database. Right after the signing secret was rotated the header holds two `v1`, one for each secret, for 24 hours, so a receiver that holds either one keeps working while it takes the new one.

## Fields the package does not know

`createSession` and `findSession` ignore a field of the answer that the package does not know, so a release of JayPay that adds a field breaks no shop. They answer only the fields of `sessionSchema`. A `status` the package does not know is refused as `INVALID_RESPONSE`, because the package cannot say whether such a session is paid.

## Do not trust the return address

Anyone can type the return address of a shop, with any `sessionId`, without paying. The return only tells the page that it is time to ask. The server decides: it reads the session from JayPay with its key, and completes the order only when the session is the one it opened for this order, its status is `PAID`, and its `orderId` and `amount` are those of the order. A member who pays 100 won for one order and returns with that session to another order must not complete the other order, which is why step 4 compares the session with the one the order holds before it asks.

A member who leaves the checkout screen returns with a session that is still `OPEN`, and one who never returns leaves an order that is not confirmed. Ask again later for such an order, or let it lapse with the session.

## Keep the key on the server

The API key takes payments in the name of the merchant. It belongs in the environment of the server, as `JAYPAY_API_KEY` above, and never in the code of a page, in a variable a bundler puts into a page, such as one that starts with `VITE_`, in a repository or in a log. Import `@jaypay/checkout/server` only from code that runs on the server.

The server entry helps: it sends the key only over `https:`, or to `localhost`, `127.0.0.1` or `[::1]`, follows no redirect, and removes the key from the code and the message of every error it throws.

## Errors

`createSession` and `findSession` throw a `JayPayError` with a `code`, a `message` and the HTTP `status`, which is `null` when no answer came.

| Code | When |
| --- | --- |
| `INVALID_API_KEY` | 401: JayPay does not know the key, or it is revoked |
| `ORDER_ID_REUSED` | 409: the `orderId` already has a session with another amount |
| `INVALID_ORDER_ID`, `INVALID_AMOUNT`, `INVALID_ORDER_NAME`, `INVALID_RETURN_URL` | 400: a field of the order is refused. `returnUrl` must be `https://`, or `http://localhost` or `http://127.0.0.1` |
| `MERCHANT_SUSPENDED` | 400: the merchant takes no payments |
| `SESSION_NOT_FOUND` | 404: no session of this merchant has the id |
| `HTTP_ERROR` | Another answer that is not 2xx and carries no code |
| `INVALID_RESPONSE` | A 2xx answer that is not a session, or a session of another order, amount or id |
| `UNREACHABLE` | No answer within 10 seconds, or no connection |
| `MISSING_API_KEY`, `INVALID_API_URL`, `INVALID_SESSION_ID` | The call was refused before anything was sent |

Any other code is the `error` of an answer of JayPay, as `docs/api-contract.md` and `docs/services.md` describe it.

## Versions

The package has its own semantic version, apart from the releases of JayPay. A change of what a shop imports or receives raises it in the same pull request, and adds a row here, the newest first. It is not published to a registry, so the version names a state of this repository.

| Version | JayPay | What changed for a shop |
| --- | --- | --- |
| `0.2.0` | 0.15.0 | A session carries `paymentStatus`. |
| `0.1.0` | 0.15.0 | `redirectToCheckout`, `checkoutUrl`, `returnedSessionId`, `createSession`, `findSession`, `paidFor` and `webhookIsGenuine`. |

## Tests

`npm test --workspace @jaypay/checkout` runs the package against a JayPay that the tests start as an HTTP server on this machine, and checks that every `ts` block above is code of `src/examples`, which the same tests run.
