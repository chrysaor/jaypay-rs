# JayPay frontend

Six sites and three packages in one npm workspace:

| Workspace | Path | What it is |
| --- | --- | --- |
| `@jaypay/web` | `apps/web` | Customer site: sign up, sign in, wallet balance and top-up, bank account, sending money, paying a merchant |
| `@jaypay/admin` | `apps/admin` | Admin console for staff: Keycloak sign-in, member search and edits, regional money totals, settlement queue |
| `@jaypay/partner` | `apps/partner` | Partner test site: signs a visitor in with their JayPay account over OIDC or over SAML and shows the claims it received |
| `@jaypay/settlement` | `apps/settlement` | Settlement site for staff: Keycloak sign-in, payouts, unpaid payments, merchant reconciliation and its schedule, and the payout stop, each view open by role and group |
| `@jaypay/shop` | `apps/shop` | Demo shop: a shelf, a basket, a Pay with JayPay button, the return from the checkout and the orders. It stands for a company outside JayPay, see [Demo shop](#demo-shop) |
| `@jaypay/developers` | `apps/developers` | Developer site: how a shop takes a payment, API keys, checkout sessions, webhooks, errors and the SDK. It only explains, see [Developer site](#developer-site) |
| `@jaypay/api` | `packages/api` | Typed fetch client that parses responses with zod, the schemas the sites read, the Keycloak sign-in flow, and the fake server tests use |
| `@jaypay/ui` | `packages/ui` | The colours, spacing, type sizes and status badges of the sites in a light and a dark theme (`theme.css`), the layout of the admin console and the settlement site (`console.css`), the pager and its page arithmetic, the words of the codes the API answers, checked against `docs/api-contract.md`, the form reader, money formatting, the times in UTC or in the time zone a person chooses, see [Times on a screen](#times-on-a-screen), the banks a payout account can be at, checked against the list of banking-service, the card, the error notice, the badge of a state (`StatusBadge`) and the reason code, reason and reference a staff action asks for (`EvidenceFields` with `useEvidence`). The demo shop keeps a look of its own |
| `@jaypay/checkout` | `packages/checkout` | The SDK a merchant takes JayPay payments with: the redirect to the checkout screen for the browser, and the checkout sessions for the server that holds the API key. See [its README](packages/checkout/README.md) |

The customer site and the admin console only call same-origin `/api/<service>/...`. The nginx image strips `/api/<service>` and forwards the rest to that service. The Vite dev servers forward `/api` unchanged to the site of the running stack, so a request from a dev server passes the gateway as one from the site does.

## Development

Node 24 or newer.

```sh
npm ci
npm run dev:web      # http://localhost:5173
npm run dev:admin    # http://localhost:5174
npm run dev:partner  # http://localhost:5175
npm run dev:settlement  # http://localhost:5176
npm run dev:shop     # http://localhost:5177
npm run dev:developers  # http://localhost:5178
npm run lint
npm test
npm run build
```

`npm test` and `npm run build` run in every workspace.

## Environment

Copy `.env.example` to `.env` to point the dev servers somewhere else. The dev servers read `frontend/.env`, and variables set in the shell win over the file. Only the dev servers read these variables. The images read none: they serve files, and the gateway forwards the API requests of both sites and the sign-in of the admin console. Each dev server reads only the variables of the services its site calls.

| Variable | Read by | Dev default |
| --- | --- | --- |
| `JAYPAY_WEB_URL` | web | `http://localhost:8090` |
| `JAYPAY_ADMIN_URL` | admin | `http://localhost:8091` |
| `JAYPAY_SETTLEMENT_URL` | settlement | `http://localhost:8097` |
| `SHOP_SERVER_URL` | shop | `http://localhost:8080` |

The dev defaults of the first two are the site ports in `infra/docker/compose.yaml`, and the third is the port of a shop-server started with `cargo run -p shop-server`. Compose publishes no service port, so a dev server reaches a service only through the gateway. Keycloak accepts the sign-in redirect of the site addresses only, so a page that needs a signed-in user does not load from a dev server.

## Admin roles

The admin console signs staff in through Keycloak with the Authorization Code flow and PKCE, built on the browser's Web Crypto API without an OIDC library. `apps/admin/src/keycloak.ts` holds the flow: it keeps the `state`, the code verifier and the page to return to in `sessionStorage` until the callback, refuses a callback whose `state` this tab did not start, and keeps the tokens only in memory. The console sends the access token as `Authorization: Bearer <token>` on every `/api` request, refreshes it 30 seconds before it expires, and ends the session on a 401 or a failed refresh. Signing out goes through Keycloak's end-session endpoint. The highest realm role in the access token picks what `apps/admin/src/permissions.ts` shows:

| Role | Members | Settlement |
| --- | --- | --- |
| Viewer | Read | Read |
| Operator | Read and edit | Read |
| Admin | Read and edit | Read |

The Settlement screen only lists the payments awaiting payout. payment-service pays each merchant and settles a payment once the bank confirms the transfer, and the gateway has no route for `POST /payment/finish-settlement`, so it answers 404 to every staff role.

Staff change their password and add an authenticator app in the Keycloak account console, linked from My account. Admins manage staff accounts in the Keycloak admin console. The server decides every request on its own, so the console only hides what a role cannot do. On a running stack, the gateway checks the staff token and the role of every `/api` request before it forwards it.

The Vite dev server of the admin console cannot sign in, because Keycloak accepts only the callback of the admin site at http://localhost:8091. Run the image through `make up` to use the console. The dev server still proxies `/api/<service>/` straight to the services, without the check.

## Partner test site

The partner test site stands for a site outside JayPay that lets a visitor sign in with their JayPay account. It calls no `/api`. It offers two buttons, and both run the Authorization Code flow with PKCE of `packages/api/src/oidc.ts` against a public Keycloak client. The OIDC button goes to the realm `customer` on the customer site, `http://localhost:8090`, and the SAML button to the realm `partner` on the partner site's own origin:

| Button | Realm | Client | Callback | Extra parameter |
| --- | --- | --- | --- | --- |
| Sign in over OIDC | `customer` | `jaypay-partner-site` | `/callback/oidc` | none |
| Sign in over SAML | `partner` | `partner-site` | `/callback/saml` | `kc_idp_hint=jaypay` |

Over SAML, the browser still speaks OIDC to the `partner` realm. That realm is a SAML service provider, and `kc_idp_hint` sends the visitor straight to its `jaypay` identity provider, the `customer` realm, which answers with a signed SAML response. A visitor who is already signed in at the customer site has a session in the `customer` realm, so neither button asks for a password.

Each button keeps its own `state` and code verifier in `sessionStorage`, so a callback is accepted only by the button that started it in this tab. After the callback the site shows which way the visitor came in and every claim of the ID token, with the issuer, name, email and membership ID first. The tokens stay in memory, so a reload signs the visitor out of the site. Sign out ends the session of the realm the visitor signed in to and returns to `/signed-out`. `apps/partner/src/keycloak.ts` holds the realm, client and extra parameter of each button.

## Settlement roles and groups

The settlement site signs staff in as the admin console does, with the client `jaypay-settlement-site` of the realm `staff`, and keeps its sign-in under `jaypay.settlement.sign-in`. It reads the highest of the realm roles `settlement-viewer`, `settlement-operator`, `settlement-manager` and `settlement-admin` and the claim `groups` of the access token. A settlement admin sees and does what a settlement manager does: the requests only an admin may send have no screen. `apps/settlement/src/views.ts` is the registry: each view names its screen, the lowest role that opens it and the groups that see it, and the menu, the routes of the app and the check before a screen calls its API all read it. Only a settlement manager sees the actions and the whole member ids, and the other roles see a member id as `10••••42`. The gateway checks the same role and groups on every `/api` request, from `settlementSite` of `deploy/charts/gateway/values.yaml`, and `apps/settlement/src/views.test.ts` fails when the two differ.

The Vite dev server of the partner site cannot sign in, for the same reason as the admin console: Keycloak accepts only the callbacks of the site behind the gateway.

## Times on a screen

`formatDateTime` and `formatTime` of `@jaypay/ui/format` write every instant in one time zone and name it, as in `Dec 25, 2026, 4:09 PM UTC`. The zone is UTC until a person chooses another under Times in: in the menu of the admin console, the settlement site and the merchant console, and at the foot of the pages of a member. The browser keeps the choice in `localStorage` for each site. A day a service answers as a date, such as the day of a bank statement, is no instant and stays as it is.

The demo shop shows its times in UTC and has no such setting, because it uses nothing of `@jaypay/ui`.

## Demo shop

The demo shop, Third Shelf Coffee Goods, stands for a company outside JayPay that takes JayPay payments on its own site. It uses `@jaypay/checkout` and nothing else of JayPay: not the client of `@jaypay/api`, not `@jaypay/ui`, and no sign-in. It calls only its own server, `backend/services/shop-server`, at same-origin `/api`.

| Screen | Path | What it does |
| --- | --- | --- |
| Shop | `/` | Lists the products of `GET /api/products` and keeps a basket. Pay with JayPay sends the product ids and quantities to `POST /api/orders`, never a price, and `redirectToCheckout` of the SDK goes to the `checkoutUrl` of the answer |
| Return | `/orders/return?orderId=<orderId>&sessionId=<sessionId>` | Reads `sessionId` with `returnedSessionId` of the SDK and asks `POST /api/orders/{orderId}/confirm`. It shows the order as complete only when the server answers `PAID`. `PENDING`, when the member came back without approving, `FAILED` and `EXPIRED` each show what happened and a Pay again button, which places a new order of the same items under a new order number |
| Orders | `/orders` | Lists the orders the server remembers |

The return address only tells the page to ask. Whether the order is paid is decided by the server, which reads the session from JayPay with its API key. The page holds no key. An address without an `orderId` or without a session id asks nothing.

The basket lives in the memory of the page, and the server keeps the orders in memory, so a restart of the server empties the Orders screen. The stack serves the shop at http://localhost:8098 from the image `jaypay/frontend-shop`, and the gateway forwards its `/api/` to shop-server.

## Developer site

The developer site is the documentation a merchant reads to take JayPay payments on its own site. It has no sign-in, calls no API and holds no key.

| Page | Path | What it explains |
| --- | --- | --- |
| Take a payment | `/` | The four steps with `curl`, and why the server reads the result and does not trust the return address |
| API keys | `/api-keys` | A key is shown once and stored as a hash, the scopes, replacing a key without a gap, revoking, and the record of who changed a key |
| Checkout sessions | `/checkout-sessions` | The two endpoints, the fields of a session and its statuses |
| Webhooks | `/webhooks` | The events, the signing secret and the five steps that verify a request |
| Errors | `/errors` | The error codes of the checkout sessions, with the HTTP status and what to do |
| The SDK | `/sdk` | `@jaypay/checkout`, with the examples of `packages/checkout/src/examples`, which the tests of the package run |
| Your keys and payments | `/account` | Links to the merchant console of the customer site |

A merchant creates, replaces and revokes its keys and sees its payments in the merchant console of the customer site, `/merchant`, which the customer realm signs in and the gateway routes for the signed-in merchant. The developer site links there and has no such screen of its own, so a key is shown in one place only and the site needs neither a sign-in nor an API route. The links go to `app.<zone>` when the site is served as `developers.<zone>`, and to http://localhost:8090 otherwise. The stack serves the site at http://localhost:8099 from the image `jaypay/frontend-developers`.

`src/reference.ts` holds the endpoints, fields, statuses, scopes, error codes and events the pages show. `src/reference.test.ts` fails when a field or a status of the two endpoints differs from `docs/api-contract.md`, when an error code, a scope or an event is not in the source of payment-service, or when the limit differs from `merchantLimit` of the gateway chart. So a release that adds a field to the checkout session fails the test until the page names it.

## Images

One `Dockerfile` builds every site. `APP` picks it.

```sh
docker build --build-arg APP=web --tag jaypay/frontend-web frontend
docker build --build-arg APP=admin --tag jaypay/frontend-admin frontend
docker build --build-arg APP=partner --tag jaypay/frontend-partner frontend
docker build --build-arg APP=settlement --tag jaypay/frontend-settlement frontend
docker run --rm -p 8080:8080 jaypay/frontend-web
```

`make images` builds all four. Each container runs nginx as uid 101 on port 8080 and serves `index.html` for every site path. Upstream hosts are resolved per request, so a container starts without its services and answers only the affected `/api` requests with 502.
