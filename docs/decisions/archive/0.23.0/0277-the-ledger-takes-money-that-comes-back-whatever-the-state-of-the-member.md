# 0277. The ledger takes money that comes back whatever the state of the member

## Release

0.23.0

## Status

accepted

## Context

money-service asked membership-service whether a member is valid in three places: when money goes into a wallet, when money leaves one, and when the refund of a payment is recorded. The first two guard new money. The third guarded money that comes back, and a payer who was no longer valid got 409 `NO_WALLET_TO_RECEIVE`: the refund stood in payment-service, an alert fired and a person had to ask again or close it. It was the one path on which money that a member had paid could not return.

Decision [0029](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0029-refund-passes-whatever-the-member-state.md) already said that the ledger gives a remittance back whatever the state of the sender. It held for `/money/refund`, the voids, the credit of a top-up and the adjustments, and not for the refund of a payment.

A member is to be valid only after registering a bank account, [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095), and members who never registered one are then made not valid. Each of them who paid before would have stood on that path.

## Options

- Keep the check and let staff ask again or close each refund.
- Keep the check and make the payer valid for the time of the refund.
- Remove the check, so that the ledger never asks about the member for money that comes back.

## Decision

`POST /ledger/refund-decisions` does not ask membership-service about the payer. The refund is checked against the debit of its payment as before, and a refund that the debit backs is recorded and reaches the wallet of the payer. Decision 0029 now holds for the refund of a payment too: no route that gives money back reads whether the member is valid.

The checks of `/money/increase` and `/money/decrease` stay. They are the last guard of new money when the state of a member changes between the acceptance of a request and the ledger.

money-service no longer answers `NO_WALLET_TO_RECEIVE`, nor 503 `MEMBERSHIP_NOT_CONFIRMED` on this route, and holds neither refusal in its code.

## What we gave up

payment-service keeps reading `NO_WALLET_TO_RECEIVE` in this release: the status of a refund, the two actions of staff, the gauge and the alert `RefundHasNoWalletToReceiveIt`. A money-service of 0.22.0 that runs beside this release still answers it. They are removed in 0.24.0.

A refund that already stands `NO_WALLET_TO_RECEIVE` does not end by itself. The sweep of payment-service reads only `REQUESTED` refunds, and nothing in this change moves the stored status. Staff ask again with a reference, and the ledger of this release records it. A refund that was first sent before the ledger decided its side is not asked again and is closed as before.

A member who is not valid receives the refund of a payment. That is intended: the money was the member's before the payment.

## When to decide again

When a rule requires that money is kept from a member, such as a sanction. That is a hold with its own state and evidence, and not a refusal of the refund.

## Links

- [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095)
- [`POST /ledger/refund-decisions`](../../../api-contract.md#post-ledgerrefund-decisions)
- [Refund](../../../flow-states.md#refund) and [refund controls](../../../runbooks/refund-controls.md)
