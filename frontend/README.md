# JayPay frontend

Four sites in one npm workspace:

| Workspace | Path | What it is |
| --- | --- | --- |
| `@jaypay/web` | `apps/web` | Customer site: sign up, sign in, wallet balance and top-up, bank account, sending money, paying a merchant |
| `@jaypay/admin` | `apps/admin` | Admin console for staff: Keycloak sign-in, member search and edits, regional money totals, settlement queue |
| `@jaypay/partner` | `apps/partner` | Partner test site: signs a visitor in with their JayPay account over OIDC or over SAML and shows the claims it received |
| `@jaypay/settlement` | `apps/settlement` | Settlement site for staff: Keycloak sign-in, payouts, unpaid payments, merchant reconciliation and its schedule, and the payout stop, each view open by role and group |
| `@jaypay/api` | `packages/api` | Typed fetch client that parses responses with zod, the schemas the sites read, the Keycloak sign-in flow, and the fake server tests use |
| `@jaypay/ui` | `packages/ui` | Form reader, money and date formatting, and the card and error notice both sites render |

The customer site and the admin console only call same-origin `/api/<service>/...`. The nginx image strips `/api/<service>` and forwards the rest to that service. The Vite dev servers forward `/api` unchanged to the site of the running stack, so a request from a dev server passes the gateway as one from the site does.

## Development

Node 24 or newer.

```sh
npm ci
npm run dev:web      # http://localhost:5173
npm run dev:admin    # http://localhost:5174
npm run dev:partner  # http://localhost:5175
npm run dev:settlement  # http://localhost:5176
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

The dev defaults are the site ports in `infra/docker/compose.yaml`. Compose publishes no service port, so a dev server reaches a service only through the gateway. Keycloak accepts the sign-in redirect of the site addresses only, so a page that needs a signed-in user does not load from a dev server.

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

The settlement site signs staff in as the admin console does, with the client `jaypay-settlement-site` of the realm `staff`, and keeps its sign-in under `jaypay.settlement.sign-in`. It reads the highest of the realm roles `settlement-viewer`, `settlement-operator` and `settlement-manager` and the claim `groups` of the access token. `apps/settlement/src/views.ts` is the registry: each view names its screen, the lowest role that opens it and the groups that see it, and the menu, the routes of the app and the check before a screen calls its API all read it. Only a settlement manager sees the actions and the whole member ids, and the other roles see a member id as `10••••42`. The gateway checks the same role and groups on every `/api` request, from `settlementSite` of `deploy/charts/gateway/values.yaml`, and `apps/settlement/src/views.test.ts` fails when the two differ.

The Vite dev server of the partner site cannot sign in, for the same reason as the admin console: Keycloak accepts only the callbacks of the site behind the gateway.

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
