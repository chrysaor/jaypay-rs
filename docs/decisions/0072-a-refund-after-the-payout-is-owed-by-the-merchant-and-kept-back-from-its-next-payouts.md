# 0072. A refund after the payout is owed by the merchant and kept back from its next payouts

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

Decision [0070](0070-a-paid-payment-is-refunded-in-full-or-in-part-until-its-payout-starts.md) refused a refund once the payout of the payment had started, with `PAYOUT_STARTED`, because the money had to come back from the merchant. #294 asks for that refund. The owner decided on 2026-12-07 how it works: a refund after the settlement is taken from the next payouts, the balance of the merchant may go below zero, and then the payouts of that merchant stop. The fee comes back in proportion and the last refund gives back all the fee that is left, a merchant refunds within 180 days of the payment and at most 20 times a payment, after that only an operator refunds with a reason and evidence, and the money goes to the wallet of the member who paid.

## Options

The owner named each choice, so only one way was built.

## Decision

- A refund of a payment whose payout started, or that is `SETTLED`, is stored with `refund.after_payout` and sent to the ledger with `afterPayout`. money-service debits `MERCHANT_RECEIVABLES:<merchantId>` by the share of the merchant instead of its payables, gives the fee back from the fee revenue and credits the wallet of the payer, in one entry.
- A settlement run starts the payout of a payment under the lock `merchant-payouts:<merchantId>`. It stores what the payout owes in `payment.payout_owed` and keeps back what the merchant owes, up to that payout, in `payment.payout_offset`. `POST /ledger/payouts` takes the offset, moves it from the receivable, and puts only the rest in the bank transfer clearing. A payout that sends 0 is confirmed and settled without a transfer. A refund while the transfer waits for the bank changes neither number, so a repeat sends the same request.
- When the merchant owes more than all its unstarted payouts are worth, no payout of it starts. Its payments wait with the reason `MERCHANT_BALANCE_NEGATIVE`, `merchant.negative_balance_since` keeps when it began, `GET /settlement/negative-balances` lists the merchant, and `MerchantBalanceNegativeTooLong` fires once it lasts longer than `PAYMENT_NEGATIVE_BALANCE_OVERDUE_AFTER_SECONDS`, 7 days in every environment.
- While a refund after a payout of a merchant waits for the ledger or for a wallet, no payout of that merchant starts, so the offset never counts a share that the ledger may still refuse.
- The reconciliation of each merchant adds `RECEIVABLE`, which compares the receivable of the ledger with the shares refunded after payouts less the offsets, and `SALES` counts the amount sent and subtracts the receivable: sales less refunds equal paid out, fees and not paid out, less the receivable.

## What we gave up

- No action of a person collects what a merchant owes or writes it off. A merchant whose balance stays negative waits for new sales, with an alert and a list.
- One open refund after a payout holds every unstarted payout of the merchant until it ends.
- The window and the count of 0070 are unchanged, and an operator refunding after the window still records a memo, not a separate piece of evidence.

## When to decide again

- When staff need to collect a debt from a merchant or write it off.
- When #295 adds the approval of a refund.

## Links

- [#294](https://github.com/chrysaor/jaypay-rs/issues/294)
- [#146](https://github.com/chrysaor/jaypay-rs/issues/146)
- [#283](https://github.com/chrysaor/jaypay-rs/issues/283)
- [0068](0068-the-payments-of-each-merchant-are-reconciled-against-the-ledger-and-the-payouts.md)
- [0070](0070-a-paid-payment-is-refunded-in-full-or-in-part-until-its-payout-starts.md)
