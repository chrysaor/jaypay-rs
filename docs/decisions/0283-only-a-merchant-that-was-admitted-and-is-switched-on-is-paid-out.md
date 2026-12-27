# 0283. Only a merchant that was admitted and is switched on is paid out

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

Since [0282](0282-a-merchant-is-a-member-that-was-admitted-with-a-checked-account.md) a member becomes a merchant by an admission that checks its bank account. The settlement did not read the admission. It paid every paid payment whose merchant was not switched off, also one of a member with a row of `merchant` that 0.22.0 stored and no admission. For a merchant without an account it kept a state of its own: the hold `NO_BANK_ACCOUNT` on the payment, the reason of the same name in the lists, the gauges and the sites, and a step of the flow that was sent again on every run. An admitted merchant has an account, so that state described a merchant that can no longer exist.

Two places decided who is paid, the condition of the payments a run reads and the reason a payment waits for, and they read the row of `merchant` each in its own way: a payment without that row was payable for the first and switched on for the second.

## Options

- Keep the hold for the case that banking-service loses an account. It keeps a state, a reason and a text on three sites for a fault of a neighbour, which is not a state of the payment.
- Give a merchant that was not admitted a reason of its own, such as `MERCHANT_NOT_ADMITTED`. It adds a state, and what the staff do about it is what the merchant does itself: apply.
- Read one definition in both places and show a merchant that was not admitted with the reason of one that is switched off.

## Decision

A merchant is paid when it has a row of `merchant` with the status `ACTIVE` and a row of `merchant_admission`. One SQL fragment, `merchant_is_paid`, says so. The payments a run reads, the payments the page of a staff member lists as payable, the claimed preparations a run sends again, the payouts a run or a staff member asks the bank about again, a new attempt after a refusal, a payment that is settled again and the reason of an unpaid payment all read it.

A paid payment of a member that was not admitted waits. No run asks banking-service about it, records it in the ledger or sends it. The lists and the gauges show it as `MERCHANT_SWITCHED_OFF`, which raises no alert, and the sites say that the merchant is switched off or was not admitted. Once the member is admitted the next run pays it, at the fee and the payout the payment stores.

A payout that was started for such a member is kept as it is: the rows of `payout`, `payout_payment`, the permits and a claimed preparation stay, and the lists of the payouts show them.

The result of a payout that was sent to the bank is followed to its end whatever the merchant is, not admitted or switched off, and nothing is sent for it. Every run asks the bank about the last attempt that is open, a staff member may ask with `ask-again`, and a claimed preparation is asked about. When the bank paid, the ledger confirms the payout and the payment is settled, because the money is with the merchant. When the bank refused or never received the transfer, the attempt takes that state, `REFUSED` or `NOT_SENT`, and that is all: a new attempt is a new transfer, so a run starts one only for a merchant that was admitted and is switched on, and `new-attempt` and `settle-again` of a staff member answer 409 until then. When banking-service holds no transfer under the id, the attempt stays `UNCONFIRMED` and the run sends it under the same id only once the merchant is paid again. A payment whose last attempt is open, or moved money that the ledger did not confirm, shows with the reason of that payout, such as `PAYOUT_UNCONFIRMED` or `PAYOUT_NOT_SETTLED`, before `MERCHANT_SWITCHED_OFF`, so its alert stays, and so does a payment with a claimed preparation and no payout, as `PAYOUT_UNCONFIRMED`. This changes a merchant that is switched off too: until now nothing asked about its payouts while it was off. The owner decided it on 2026-12-28, because money that left the bank account of JayPay is traced whoever it went to.

A refund does not read the definition. A payment of a member that was not admitted is refunded as before.

The hold `NO_BANK_ACCOUNT`, the reason of the same name, the reading of `BANK_ACCOUNT_NOT_VALID` as that hold and the step `SETTLEMENT_STARTED` in progress are gone. The request of an admission still answers 400 `NO_BANK_ACCOUNT`. When banking-service answers that it knows no account of an admitted merchant, the run holds nothing, pays nothing of that merchant, logs an error that names the merchant and ends as `ACCOUNTS_UNANSWERED`. The payment waits as `NOT_TRIED`, and `PaidPaymentNotPaidOut` fires after an hour.

Migration 0065 of payment-service clears `settlement_hold` and `settlement_held_at` where the hold is `NO_BANK_ACCOUNT` or `BANK_ACCOUNT_NOT_VALID`. It updates the rows that match and takes no lock on the table. Migration 0063 stays as it was released to `main`.

With 0.22.0 in the same environment: payment-service of 0.22.0 pays a payment of a merchant that was not admitted, because it does not know the admission, and can write either hold again. This release reads such a value as no hold, so the payment waits for the reason it would have without it, and a run pays it. A payout the ledger records clears whatever hold the row carries, so the value goes with it.

## What we gave up

- The lists do not tell a merchant that is switched off from one that was not admitted. The page of the merchant in the admin console answers 404 for the second.
- A payout that banking-service holds no transfer of stays `UNCONFIRMED` with its alert while its merchant is not admitted or switched off, until the merchant is paid again or a staff member closes it.
- A payout of a merchant whose payouts are stopped or that is not reconciled still shows as `MERCHANT_PAYOUTS_STOPPED` or `MERCHANT_NOT_RECONCILED` before the reason of the payout, as before. The runs ask about it all the same.
- An account that banking-service lost shows as `NOT_TRIED` with an error in the log, not as a reason of its own.
- A hold of before that 0.22.0 writes beside this release stays on a payment that is never paid out, such as one refunded in full, until a later migration clears it.

## When to decide again

When a merchant can withdraw its admission, when the payouts of a merchant that is not paid must be followed without it, or when banking-service can remove an account.

## Links

- [#1093](https://github.com/chrysaor/jaypay-rs/issues/1093)
- [The states of a settlement](../flow-states.md)
- [0278](0278-banking-service-chooses-the-account-of-a-payout.md)
