# 0308. The forecast of a merchant adds its busiest day for each day of the stop

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

A batch takes 10,000 payments at most, and a merchant with more ready gets no batch at all, [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md). The cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) stops every payout for days, and the payments of those days wait together. The third plan, approved by the owner on 2026-12-31, forecasts for each merchant before anything is closed, weekends included, and does not start when a merchant would have more than one batch takes: a merchant with 2,001 payments a day has 10,005 after five days, whatever the limit of the amount is.

## Options

1. The average of the last days.
2. The busiest day of the last 28 days, for each day of the stop.
3. A model of the days of the week.

## Decision

Option 2, `GET /payment/old-payouts/forecast?days=<n>`, for the staff, read only.

- What waits now: every payment of the merchant that is `PAID`, with the amount it would send.
- The busiest day: the day of the business zone, among the last 28 and today, on which most payments of the merchant were approved that are `PAID` or `SETTLED` now.
- The forecast is what waits plus the busiest day for each of the `days`, 1 to 31, which are calendar days. `overABatch` is true when it has more than 10,000 payments.
- payment-service has the number 10,000 as a constant of its own. The ledger decides for a real batch.

The average hides the day that breaks the limit. A model needs more history than a cutover that happens once is worth, and an answer that is too high only stops the cutover before anything was closed.

## What we gave up

- A merchant that grows faster than its last 28 days is forecast too low. The forecast is read again after the closure, and the stop is watched merchant by merchant.
- A payment that is already in a batch is counted as waiting. Before the cutover no batch exists, and afterwards the number is too high and not too low.
- The forecast does not say whether a merchant has a payout account or when its first batch can leave. `GET /payment/payout-accounts/preview` answers for the account.
- The limits of the amount are not compared. They are zero until the owner sets them.

## When to decide again

When a batch can take more than 10,000 payments or a merchant can get more than one batch a day, or when the forecast was too low for a merchant in a rehearsal.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The route](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#get-paymentold-payoutsforecast), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md)
