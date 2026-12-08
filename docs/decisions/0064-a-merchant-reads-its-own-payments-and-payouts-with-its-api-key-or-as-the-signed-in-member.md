# 0064. A merchant reads its own payments and payouts, with its API key or as the signed-in member

## Release

0.14.0

## Status

accepted. That a merchant reads that it is switched off but not since when or why is resolved by [0066](0066-every-change-of-the-terms-of-a-merchant-is-recorded-with-its-reason.md), which stores and answers both

## Context

The review of 2026-12-06, which read the service from the side of each party, found that a merchant cannot see its money. `GET /payment/history/{membershipId}` reads by payer, the list of payouts of [#266](https://github.com/chrysaor/jaypay-rs/issues/266) is for staff, and with an API key a merchant reads one checkout session at a time, without the fee and with `SETTLED` shown as `PAID`. The owner decided the same day that every merchant must be able to check that its sales and its payouts are right and that nothing is missing. [#281](https://github.com/chrysaor/jaypay-rs/issues/281) asks for the list of payments a merchant received and the sums of a period, and [#282](https://github.com/chrysaor/jaypay-rs/issues/282) for its payouts, the reason a paid payment is not paid out and whether the merchant is switched off. Both say that only the merchant itself reads them, with its API key and as the signed-in corporate member through the gateway, and that staff reads the same for any merchant.

## Options

For who reads, the issues name both ways of the merchant and staff, so there was no choice between them, only of how one request is told from another.

For paging, the instructions for this work named the way of an existing list of the service, and a cursor when there is none. payment-service had no paged list. membership-service pages `GET /memberships` with `page` and `size`, the page numbers of the Java version.

For the signed-in member, two sites of the gateway could carry the reads: the customer site, which signs members in and sends `X-JayPay-Member-Id`, and the partner site, which serves only its pages and routes no API.

## Decision

- The reads are `GET /merchants/{merchantId}/payments`, `GET /merchants/{merchantId}/payments/summary` and `GET /merchants/{merchantId}/payouts`, under the path of the merchant that `GET /merchants/{merchantId}` and its API keys already use, and `GET /merchants/{merchantId}` answers the merchant itself too, for its status.
- payment-service reads a request in this order. A request of the customer site reads only the merchant that is the signed-in member, or answers 403 `NOT_YOUR_MEMBERSHIP`, the rule of `GET /payment/history/{membershipId}`. A request of the admin console, which names the staff member in `X-JayPay-Staff`, reads any merchant, and its `Authorization` header holds the staff token and is not read as an API key. Any other request with an `Authorization` header needs an API key that is not revoked, or answers 401 `INVALID_API_KEY`, and the key of another merchant answers 403 `NOT_YOUR_MERCHANT`.
- The customer site carries the reads of the signed-in member, because it is the site that signs a member in and sends the member number. The admin console routes the three lists for every staff role, as the other reads of settlement.
- A list pages from a cursor: `before` and `nextBefore`, the id of the last row of a page, newest first, because payment-service had no paged list. `size` is 50 when it is not sent and at most 200, the size of the payout list of #266.
- The period is that of the request of a payment or a payout, `from` included and `to` not, in the list and in the summary alike, so the sums of a period are the sums of its rows. The summary counts the `PAID` and `SETTLED` payments, and `sales` is `paidOut + fees + notPaidOut` because each payment stores a fee and a payout that add up to its amount.
- A `PAID` payment in the list carries the reason of `GET /settlement/unpaid-payments`, read as #266 reads it, and a payout that did not pay carries `PAYOUT_UNCONFIRMED` or `PAYOUT_REFUSED` and a `refusalCode` that stays null until banking-service stores why the bank refused.

## What we gave up

- The gateway routes no endpoint that takes an API key yet, as for the checkout sessions of 0044, so a merchant server reads through the service directly until those routes come.
- A request with none of the three marks reads any merchant, as the other endpoints of payment-service trust the network behind the gateway.
- The customer site routes the reads for every signed-in member, and a member that is not a merchant reads empty lists of its own number.
- A payment counts in the period of its request, so one approved or paid out on the next day counts on the day it was requested.
- A merchant reads that it is switched off but not since when or why, which payment-service does not store yet.

## When to decide again

- When the partner site signs merchants in, its routes take the reads from the customer site.
- When banking-service stores the reason of a refusal and payment-service the time and reason a merchant was switched off, the answers carry them.

## Links

- [#281](https://github.com/chrysaor/jaypay-rs/issues/281)
- [#282](https://github.com/chrysaor/jaypay-rs/issues/282)
- [0044](archive/0001-0050/0044-a-merchant-takes-a-payment-through-a-checkout-session.md)
- [0058](0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md)
