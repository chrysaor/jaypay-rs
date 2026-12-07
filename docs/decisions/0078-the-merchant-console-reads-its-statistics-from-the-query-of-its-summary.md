# 0078. The merchant console reads its statistics from the query of its summary

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

#285 asks that a merchant signs in and sees the summary of its sales, what it is owed, its payments, its payouts with the reason of one that failed, and a statement of a period to download as CSV whose lines add up to its totals, on the partner site or on the customer site for a corporate member. The review of 2026-12-06 found it missing, and the owner decided that every merchant must be able to check that its sales and its payouts are right.

The owner widened it on 2026-12-07: sales, count, fees and payouts for each day, week and month as a chart and a table, the share of failed and unpaid payments, the average time from a payment to its payout, a comparison with the period before, and the result of the reconciliation of #283. The numbers come from the same queries as the summary of #281, so that a chart and a statement cannot disagree.

The instructions for the step set the rest: the refunds, the webhook endpoints and the API keys of the merchant in the same console; a secret or a key shown once with a warning that it cannot be shown again; the API that refuses another merchant, not a gateway that hides it; a cap on the period of the statistics and a documented time zone; a CSV that defends against formulas; and a chart with at most one light dependency and the same numbers in a table.

## Options

The issue names the partner site and the customer site. The console was built on the customer site, where a corporate member signs in with the member number that is its merchant id, and the reads of a merchant already check that number. The other choices were named by the instructions, so only one way was built.

## Decision

- `GET /merchants/{merchantId}/statistics` answers the figures of the summary for each `DAY`, `WEEK` or `MONTH` of a period, and their total. One SQL fragment of payment-service holds the figures and the rows they read, and the summary, each bucket and the total run it, so the buckets add up to the total and the total is the summary of the same period. A test checks each figure of the buckets against the summary, and the sales, the fees and the count against the statement.
- A bucket starts at midnight in the `timeZone` the request names, an IANA name PostgreSQL knows, `UTC` when none is sent. A week starts on Monday. The period is required and at most 366 days. The console sends the time zone of the browser.
- The summary also answers the fees before refunds, the count of every payment and of the failed ones, the paid ones not paid out, and the seconds from approval to payout of the paid out ones, so the console computes the shares and the average without another query.
- The customer site has a merchant console for a corporate member: the overview with the comparison with the period of the same length before, the chart and its table, and the reconciliation; the payments and the payouts with their reasons; the statement; the refunds; the webhooks; and the API keys. The chart is SVG drawn by the site, with no new dependency.
- The site builds the CSV from the statement, checks that the lines add up to the totals and downloads nothing when they do not, and puts `'` before a text cell that starts with `=`, `+`, `-`, `@`, a tab or a carriage return.
- A member of the customer site asks for a refund of a payment of its own merchant, and the refund keeps `MEMBER` and `member:<membershipId>` as its requester, under the rules of a merchant.
- The gateway routes these endpoints on the customer site only. The admin console still routes no registration and no rotation of a webhook endpoint, so a signing secret goes out only to the merchant.

## What we gave up

- A bucket without payments is left out, so the chart has no bar and the table no row for a day without payments.
- A payment counts in the bucket of its request, while the statement dates a refund by the time it succeeded, so the refunds of the statistics and of the statement of the same period can differ.
- The partner site has no console.

## When to decide again

- When a merchant needs the statistics of more than a year, or by hour.
- When the partner site becomes the site of the merchants.

## Links

- [#285](https://github.com/chrysaor/jaypay-rs/issues/285)
- [#281](https://github.com/chrysaor/jaypay-rs/issues/281)
- [#283](https://github.com/chrysaor/jaypay-rs/issues/283)
- [0074](0074-a-merchant-is-told-about-its-refunds-by-a-signed-webhook-sent-at-least-once-from-the-outbox.md)
