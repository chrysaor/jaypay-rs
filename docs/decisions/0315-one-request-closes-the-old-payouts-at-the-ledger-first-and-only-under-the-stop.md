# 0315. One request closes the old payouts, at the ledger first and only under the stop

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) ends the old way of paying a merchant with two rows that are never deleted: [the closure of the old sender](0299-the-old-payout-sender-is-closed-where-the-bank-is-written.md) at banking-service and [the closure of the single grant](0300-the-single-grant-of-the-ledger-is-closed-under-the-lock-of-the-budget.md) at money-service. Nothing wrote either. The handover, the seed and the previews were routes of payment-service that [the gateway did not route](0306-one-request-of-the-staff-hands-one-payout-of-the-old-sender-over.md), and with proven identities no person can call a service directly as the staff.

Closing cannot be undone, and after it a merchant is paid only by a batch. So it must not happen while payouts run, and a request that closed one side and not the other must not leave money able to leave twice.

## Options

1. Two requests of the staff, one to each service, in an order the runbook names.
2. One request to payment-service that closes banking-service first and the ledger second.
3. One request to payment-service that closes the ledger first, only while the staff stopped every payout, and banking-service second.

## Decision

Option 3, `POST /payment/old-payouts/closure`, with `GET` on the same path to read where it stands.

- **The ledger first.** The stop of the payouts is a block of money-service. Only there can the check of the stop and the row of the closure be one transaction: the closure takes the lock of the budget, then the shared lock of the control row that a stop and a lift take alone, and reads the block in the next statement. A lift under way makes the closure wait and then refuse, and a closure under way makes the lift wait until the row is committed. With the bank first, a stop lifted between the two steps would leave the old sender closed for good and the ledger refusing, with no request that ends it.
- **Half closed is the safe half.** With the ledger closed and the bank open, the old sender gets no grant, banking-service designates no payout account and the handover waits with `OLD_SENDER_NOT_CLOSED`. Nothing leaves either way.
- **The same request ends it.** A side that has its row answers with that row and writes nothing, whoever asks and with whatever reason, and also after the stop was lifted. So once the ledger is closed, payment-service goes on to the bank without asking about the stop again. The answer names who closed each side and when, which can be another person than the caller.
- **Only a stop of the staff counts.** A block of one merchant does not stop every payout, and a block the ledger opened itself is lifted by the ledger.
- **What the request enforces before it closes**: the stop, and that no merchant already waits for more than the 10,000 payments of one batch, because such a merchant would get no batch at all afterwards. It reads its own database for that and only while the ledger is open.
- **What it leaves to the person**: the forecast for the days ahead, a payment without a day of approval and an attempt that proves nothing. Each of them is judged better after the closure, when banking-service says `NOT_SENT` and no new attempt can start, and none of them can make money leave twice.
- **One field against a mistake.** The body carries `irreversible: true`. A body written for the handover, which has the same other fields, closes nothing.
- **The two inner requests** take only payment-service with a proven identity. banking-service closes without reading the stop: the ledger looked before.
- **The admin console routes the steps of the cutover**: the two previews, the forecast, the read of the transfers, the closure and its read for the role `admin`, and the three writes, the closure, the handover and the seed, with the roles of the token passed on, so that payment-service still asks for `settlement-admin`. This replaces the last point of [0306](0306-one-request-of-the-staff-hands-one-payout-of-the-old-sender-over.md). The customer site gets none of them, and a test of each front end holds that.

Option 1 leaves the order and the stop to a person. Option 2 can end half closed with no way on.

## What we gave up

- A writer needs two roles in one token, `admin` of the console and `settlement-admin`. The table of roles of the console knows `viewer`, `operator` and `admin` only, and a route for `settlement-admin` alone would change that structure. No user of the local realm holds both.
- The run id is checked and logged and not kept: the two rows have no column for it, and a column was not worth a migration for routes that go away.
- The count of the payments that wait and the closure are not one transaction. A merchant can pass 10,000 between the two.
- The console has no page for these routes. They are sent by hand with the token of the staff member.

## When to decide again

When the old sender is removed: the routes, the two inner requests and the routes of the gateway go with it. Earlier, if the console gets a role for the settlement staff.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The route](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#post-paymentold-payoutsclosure), [the closure at the ledger](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/flow-states.md#the-closure-of-the-single-grant), [the closure at the bank](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/flow-states.md#the-closure-of-the-old-payout-sender), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#close-the-old-payouts)
