# 0075. Settlement runs on a site of its own, whose views open by role and group

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

The Payouts page of [#266](https://github.com/chrysaor/jaypay-rs/issues/266) and the routes of the payouts, the unpaid payments, the reconciliation of each merchant and the payout stop were on the admin console, open to its roles `viewer`, `operator` and `admin`. Those roles say how much a person may do across every screen of the console and nothing about the team a person is in. [#35](https://github.com/chrysaor/jaypay-rs/issues/35) asks for a site for the people who run settlement, where a role says how deep a person reads and what the person may do, and a group says which views the team of the person gets.

## Options

- Widen the admin console with the settlement screens and new roles.
- Add a fourth site, with its own frontend app, gateway listener, port and client in the staff realm. The owner chose this on 2026-11-29.

On 2026-11-30 the owner kept the groups as proposed, `finance`, `merchant-operations` and `risk`, and the member ids masked as `10••••42` below the manager. On 2026-12-07 the owner decided that the settlement screens go to the settlement site now, not into the admin console first, that [#288](https://github.com/chrysaor/jaypay-rs/issues/288) is merged into #35, and that the roles of #35 decide who sees and who acts.

## Decision

- `frontend/apps/settlement` is served by `frontend-settlement` behind the gateway listener `settlement` on port 8097, NodePort 30097 in an environment with node ports. It signs staff in to the realm `staff` as the public client `jaypay-settlement-site`, whose tokens carry the audience `jaypay-settlement-site` and the Keycloak groups in the claim `groups`.
- The realm `staff` holds the roles `settlement-viewer`, `settlement-operator` and `settlement-manager`, each admitting the ones below, and the groups `finance`, `merchant-operations` and `risk`.
- `settlementSite` of the gateway chart lists the groups of each view and, for each route, its view and the lowest role. The gateway answers 403 unless the role of the token admits the route and one of its groups is a group of the view. The roles of the admin console open no route of the site, and a token of the admin console answers 401.
- `apps/settlement/src/views.ts` is the registry of the views, which the menu and the routes of the app read. `views.test.ts` fails when it differs from `settlementSite`, when a screen is not in it, or when a role of the admin console opens a route.
- The site has the pages Payouts, Unpaid payments, Merchant reconciliation, Reconciliation schedule and Payout stop. The admin console loses the Payouts page and every route under `/settlement/` of payment-service. Every action needs a settlement manager.

| View | Lowest role | Groups |
| --- | --- | --- |
| payouts | settlement-operator | finance, merchant-operations |
| unpaid-payments | settlement-operator | finance, merchant-operations |
| merchant-reconciliation | settlement-operator | finance, merchant-operations, risk |
| reconciliation-schedule | settlement-viewer | finance |
| payout-stop | settlement-viewer | finance, risk |

## What we gave up

- The gateway is the only check of the role and the groups. payment-service does not read the registry yet and answers whole member ids to every role, so only the site masks them. That is the second step of #35.
- The groups of each view are a proposal of the PR, which the owner confirms.
- No person stops the payouts by hand. Only a settlement run stores a stop, and the site shows and lifts it.
- Overview, Payments, the Ledger and the exports of #35 are not built yet.
- A person needs a second account, or the settlement roles on the same account, to use both the admin console and the settlement site.

## When to decide again

- When payment-service checks the registry on each request.
- When a team needs to see only some merchants or regions, which groups do not express.

## Links

- [#35](https://github.com/chrysaor/jaypay-rs/issues/35)
- [#288](https://github.com/chrysaor/jaypay-rs/issues/288)
- [#266](https://github.com/chrysaor/jaypay-rs/issues/266)
