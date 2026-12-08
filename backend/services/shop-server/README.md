# shop-server

The server of the demo shop, Third Shelf Coffee Goods. It stands for a company outside JayPay that takes JayPay payments on its own site: it holds the API key of a merchant, opens a checkout session for each order and completes an order only after JayPay says its session is paid. The page of the shop is `frontend/apps/shop`. Both run in the Compose stack and in the environments local and dev, not in prod: the shop is http://localhost:8098, and `make shop-key` gives the server its key, see [docs/services.md](../../../docs/services.md#shop-server).

The SDK of the same flow for a server in TypeScript is `@jaypay/checkout/server` in `frontend/packages/checkout`. This server is written in Rust, like every service of the repository, so it calls the two endpoints itself and does not use the SDK.

## Endpoints

The service port is 8080 and the management port, with `/health`, `/health/live`, `/health/ready` and `/metrics`, is 9080, as for every service.

| Method | Path | What it does |
| --- | --- | --- |
| GET | `/api/products` | Lists the four products with `productId`, `name`, `description` and `price` |
| POST | `/api/orders` | Takes `{"items":[{"productId","quantity"}]}`, works out the amount from its own prices, opens a checkout session at JayPay and answers `{"order", "checkoutUrl"}` |
| POST | `/api/orders/{orderId}/confirm` | Takes `{"sessionId"}` from the return address, reads the session of the order from JayPay and answers the order |
| GET | `/api/orders` | Lists the orders it remembers, newest first |

An order is `orderId`, `orderName`, `amount`, `status`, `items` with `productId`, `name`, `unitPrice` and `quantity`, and `createdAt`. Its status is `PENDING`, `PAID`, `FAILED` or `EXPIRED`.

- `POST /api/orders` ignores every amount and price the page sends. An order holds products of the shop, each once, in a quantity from 1 to 20, and anything else answers 400 `INVALID_ORDER` before JayPay is asked. The order id is `order-` and 32 hex digits, the name is the first product and the number of the others, and the return address is `<SHOP_URL>/orders/return?orderId=<orderId>`. When JayPay does not answer, refuses, or answers a session of another order or amount or one that is not `OPEN`, the answer is 502 `CHECKOUT_NOT_OPENED` and no order is stored. `checkoutUrl` is `<JAYPAY_SITE_URL>/checkout/<sessionId>`.
- `POST /api/orders/{orderId}/confirm` does not trust the return address. An unknown order answers 404 `ORDER_NOT_FOUND`. A `sessionId` that is not the session this server opened for the order answers 409 `SESSION_MISMATCH` and JayPay is not asked, so the paid session of one order completes no other order. Otherwise the server reads the session with its key, and the order becomes `PAID` only when the session is `PAID` and its id, `orderId` and `amount` are those of the order. A session of another order or amount answers 409 `SESSION_MISMATCH`. `OPEN` leaves the order `PENDING`, and `FAILED` and `EXPIRED` end it. When JayPay does not answer, the answer is 503 `PAYMENT_NOT_CONFIRMED` and the order stays `PENDING`, so the page asks again. An order that is over is answered without asking JayPay.

## Environment

Every setting comes from the environment and none has a default. The server does not start when an address is missing. Without `JAYPAY_API_KEY`, or with an empty one, it starts, warns in its log, serves the products and the orders, and answers every new order 502 `CHECKOUT_NOT_OPENED` without asking JayPay, because the key of a stack exists only after a merchant of that stack created it.

| Variable | What it is |
| --- | --- |
| `JAYPAY_API_URL` | Where `POST /checkout/sessions` and `GET /checkout/sessions/{sessionId}` of payment-service answer. A path in it is kept, so the address of a gateway route works |
| `JAYPAY_SITE_URL` | The customer site of JayPay, which serves `/checkout/<sessionId>` to the browser of the member |
| `SHOP_URL` | The public address of the shop, for the return address. JayPay takes `https://`, or `http://localhost` and `http://127.0.0.1` |
| `JAYPAY_API_KEY` | The API key of the merchant the shop is, which the merchant creates on the API keys screen of the merchant console, with the scope `CHECKOUT`. A value with a space or a control character stops the start |
| `OTEL_EXPORTER_OTLP_ENDPOINT`, `RUST_LOG` | As for every service |

The key is sent only as `Authorization: Bearer <key>` to `JAYPAY_API_URL`. It is in no log line, span, error or answer: the log of a refusal holds the status and the error code of JayPay, and the code only when it is capitals and underscores.

## Limits

- The orders live in memory. A restart forgets them, a second instance does not see the orders of the first, and only the newest 500 are kept. An order that was forgotten cannot be confirmed, though its payment stands at JayPay.
- Nobody signs in. Every visitor sees every order, and anyone can place an order, which opens a session at JayPay. The gateway takes at most 60 requests a minute from one address on `/api/` of the shop in a cluster, and has no limit in Compose.
- An order is confirmed only when its page returns and asks. A member who pays and closes the browser leaves an order that stays `PENDING`. The webhooks of [#201](https://github.com/chrysaor/jaypay-rs/issues/201) are the answer to that.
- The prices are constants in `src/domain.rs`.

## Run it

```sh
cd backend
JAYPAY_API_URL=<payment-service> JAYPAY_SITE_URL=<customer site> SHOP_URL=http://localhost:5177 SERVICE_IDENTITY=declared JAYPAY_API_KEY=<the key> cargo run -p shop-server
cd ../frontend && npm run dev:shop
```

The dev server of the page forwards `/api` to `http://localhost:8080`, or to `SHOP_SERVER_URL`.

## Tests

`cargo test -p shop-server` starts a JayPay of its own as an HTTP server and needs no Docker. It checks that the amount comes from the price list, that an order is completed only by its own paid session of the same order and amount, that the paid session of another order completes nothing, that the server does not start with a key that cannot be sent, that without a key it asks JayPay for nothing, and that the key is in no log line and in no answer.

## The API key

The key of a stack exists only after a merchant of that stack created it, so shop-server starts without one. Without `JAYPAY_API_KEY`, or with an empty one, it warns in its log, serves the products and the orders, and answers every new order 502 `CHECKOUT_NOT_OPENED` without asking JayPay.

In Compose `make shop-key` gives it a key, with `scripts/stack/shop_key.py`:

1. It signs up the member `third-shelf@example.com`, or signs in when the member exists, and makes it a corporate account as the staff operator.
2. As that merchant it creates a key with the scope `CHECKOUT` through the customer site, as the merchant console does, and writes it to `SHOP_JAYPAY_API_KEY` in `infra/docker/.env`. It prints the first characters and the id of the key, never the key.
3. It starts shop-server again with the new key.
4. It revokes every other key of the merchant that is still valid, after it checked that the key in `.env` is one of the valid keys. A key that the shop no longer uses does not stay valid.

Running it again replaces the key the same way: the new key works before the old one is revoked. `make e2e` runs the same steps first, unless `E2E_SHOP_URL` names a shop that already holds a key, and then drives the round trip in a browser: `frontend/e2e/shop-checkout.spec.ts` orders on the shop, signs the member in on the checkout screen, opens the return address before paying and sees the order unpaid, approves, sees the shop complete the order, and finds the payment in the event flow of the admin console. `scripts/stack/init-env.py` keeps the value over a `make up`. After `make seed` or any other removal of the database of payment-service the key in `.env` names a key that no longer exists, JayPay answers 401 `INVALID_API_KEY`, and `make shop-key` creates a new one.

In a cluster nothing creates the key. A merchant of the environment creates one in the merchant console, the Secret `jaypay` takes it under `SHOP_JAYPAY_API_KEY`, and the pods of shop-server are restarted. `make k8s-up` copies `infra/docker/.env` into the Secret, so the local cluster starts with the key of the Compose stack, which its own payment-service does not know.
