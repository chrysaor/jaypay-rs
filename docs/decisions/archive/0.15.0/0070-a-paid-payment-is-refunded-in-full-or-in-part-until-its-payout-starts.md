# 0070. A paid payment is refunded in full or in part until its payout starts

## Release

0.15.0

## Status

accepted

## Context

A payment could only be paid out. A merchant had no way to give a customer the money back, and staff had none either. The owner decided on 2026-12-07, in the comment on #146, how the first step of refunds works, and #293 asks for it: a refund is its own row with a state that is never unknown, the database keeps the refunds of a payment within the payment, and one ledger transaction moves the money of one refund.

## Options

The owner named each choice, so only one way was built:

- Partial refunds for every merchant, with `AWAITING_APPROVAL` kept as a state for an approval step that #295 adds.
- Only a `PAID` payment whose payout has not started is refunded. Anything else is refused with `PAYOUT_STARTED`, and a lock keeps a refund and a settlement run of the same payment apart.
- The fee comes back in proportion and is stored on the refund, and the last refund gives back all the fee that is left.
- The money goes to the wallet of the member who paid. When that wallet cannot take it, the refund waits as `NO_WALLET_TO_RECEIVE` and the ledger does not move.
- A merchant refunds within 180 days of the payment, at most 20 times a payment, both read from the environment.
- No state ends as unknown, and every action of a person records who took it.

## Decision

- `POST /payments/{paymentId}/refunds` takes `amount`, all that is left when it is not sent, `reason`, `memo` and `expectedRefundableAmount`, with a required `Idempotency-Key`. The merchant of the payment sends it with an API key, or staff send it with `X-JayPay-Staff` and a memo. The same key with the same body answers the same refund, and with another body 409 `IDEMPOTENCY_KEY_REUSED`.
- The request locks the payment row, checks the payment, the window, the count and the amount, and stores the refund in the same transaction as the running totals `refunded_amount`, `refunded_fee` and `refund_count` of the payment, which a check constraint keeps within the price and the fee. A request it refuses is stored as a `REFUSED` row with its reason. A settlement run marks `payout_started_at` under the same lock before it records a payout, and only when no refund is open, so a payment is refunded or paid out and never both.
- money-service records each refund as one entry, `refund:<paymentId>:<refundId>`: the share of the merchant out of its payables, the fee back out of the fee revenue, and the price back into the wallet of the payer. It refuses a refund of a payment whose payout it recorded, of more than the payment or the fee, or for another payer or merchant.
- A refund the ledger did not answer stays `REQUESTED` and the sweep asks again under the same entry key. A `NO_WALLET_TO_RECEIVE` refund waits for an operator, who asks again or closes it with a reason in `review_action`. Closing gives the amount back to what is refundable.
- A partly refunded payment pays out its payout less the shares refunded, and a payment refunded down to the fee it keeps pays out nothing. The reconciliation of each merchant counts the refunds in `SALES`, `PAYABLES` and `FEES`, and `REFUNDS` compares the refund entries of the ledger with the refunds of the merchant.

## What we gave up

- A refund after the payout started, which needs money back from the merchant, is refused. #146 brings it.
- An API key refunds whatever it is for. Keys have no scope yet.
- The deadline of #293 is the sweep, which asks again every minute and never gives up. An alert names a refund that waits more than 15 minutes.
- Staff refund after the 180 days, because the limit is written for a merchant.
- The event flow service does not know the flow type `REFUND` yet, so the admin console shows no refund flow.
- No screen shows refunds yet.

## When to decide again

- When #295 adds the approval of a refund, or #146 the refund of a payment paid out.
- When API keys get scopes.

## Links

- [#293](https://github.com/chrysaor/jaypay-rs/issues/293)
- [#146](https://github.com/chrysaor/jaypay-rs/issues/146)
- [#295](https://github.com/chrysaor/jaypay-rs/issues/295)
- [0064](../0.14.0/0064-a-merchant-reads-its-own-payments-and-payouts-with-its-api-key-or-as-the-signed-in-member.md)
- [0068](../0.14.0/0068-the-payments-of-each-merchant-are-reconciled-against-the-ledger-and-the-payouts.md)
