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
- The second step of #35 makes payment-service refuse by itself. The gateway writes the claims `realm_access.roles` and `groups` into `X-JayPay-Staff-Roles` and `X-JayPay-Staff-Groups`, and removes both, with `X-JayPay-Staff` and `X-JayPay-Service`, from what a client sends on every listener. payment-service holds the registry in `src/adapter/settlement_site.rs` and answers 403 `VIEW_NOT_OPEN` on a route under `/settlement/` whose role or view the staff member lacks, 403 `VIEW_NOT_REGISTERED` on a route the registry does not hold, and 403 `SERVICE_NOT_NAMED` to a call without a staff member that does not name its service in `X-JayPay-Service`, the rule of [#292](https://github.com/chrysaor/jaypay-rs/issues/292). `settlementSite` of the gateway stays the source: `views.test.ts` and `tests/settlement_site.rs` of payment-service fail when the registry of the app or of the service differs from it, and the second also when a route under `/settlement/` is served outside the registry.
- Below the settlement manager payment-service answers the member ids `merchantId`, `franchiseId`, `requestMembershipId` and `membershipId` masked as `10••••42`, and the site masks them again. A call of a named service gets them whole.
- A settlement manager stops every payout or the payouts of one merchant with a reason code, a reason and an optional reference through `POST /settlement/payout-stop`. The stop is a row of `payout_stop`, the table of the stop of the reconciliation, with the cause `STAFF`, the staff member, the reason code, the reference and the merchant, written in the transaction of the stop. A trigger refuses to delete a row and to change one except to fill its lift once. A second stop of the same scope answers 409 `PAYOUTS_ALREADY_STOPPED`. Neither reconciliation lifts a stop, and the payments of a stopped merchant wait with the reason `MERCHANT_PAYOUTS_STOPPED`. The Payout stop page has the buttons.
- The refusals of a lift and of a call without a staff member name the settlement site with the admin console.

| View | Lowest role | Groups |
| --- | --- | --- |
| payouts | settlement-operator | finance, merchant-operations |
| unpaid-payments | settlement-operator | finance, merchant-operations |
| merchant-reconciliation | settlement-operator | finance, merchant-operations, risk |
| reconciliation-schedule | settlement-viewer | finance |
| payout-stop | settlement-viewer | finance, risk |
| approvals | settlement-operator | finance, merchant-operations, risk |
| refunds | settlement-operator | finance, merchant-operations, risk |
| webhook-deliveries | settlement-operator | merchant-operations |

The owner confirmed the groups of each view on 2026-12-07, and added risk to approvals and to refunds, whose view also holds the negative balances.

## What we gave up

- On Compose `X-JayPay-Service` is a name the caller gives, not a proof of who calls, and a call inside the network that names any service reads the settlement routes with whole member ids. On Kubernetes [0076](0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md) proves the name, and no service is listed as a caller of a settlement route, so only the gateway reaches them.
- On Compose payment-service trusts the roles and groups headers as the gateway wrote them, as it trusts `X-JayPay-Staff`, so a call inside the network that sets them passes. On Kubernetes only the gateway may send them, [0076](0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md).
- The previous release runs on this schema at a cost. payment-service of the previous release, 0.13.0, and of 0.14.0, whose SQL for `payout_stop` is the same, reads the newest row of `payout_stop` as the stop of every payout, so it holds every payout while one merchant is stopped. Its stop is stored with the cause `LEDGER` and no merchant, which the checks of this schema accept, and its lift lifts every stop in force, a stop of a merchant included. It fails closed and pays nothing it should not.
- A stop of one merchant does not move `jaypay_settlement_payouts_stopped`, which stays the gauge of every payout. It shows in `jaypay_settlement_unpaid_payments{reason="MERCHANT_PAYOUTS_STOPPED"}` and `PaidPaymentNotPaidOut` after an hour, and no alert of its own fires at once.
- Overview, Payments, the Ledger and the exports of #35 are not built yet.
- A person needs a second account, or the settlement roles on the same account, to use both the admin console and the settlement site.

## When to decide again

- When a team needs to see only some merchants or regions, which groups do not express.

## Links

- [#35](https://github.com/chrysaor/jaypay-rs/issues/35)
- [#288](https://github.com/chrysaor/jaypay-rs/issues/288)
- [#266](https://github.com/chrysaor/jaypay-rs/issues/266)
- [#292](https://github.com/chrysaor/jaypay-rs/issues/292)
- [#305](https://github.com/chrysaor/jaypay-rs/issues/305)
