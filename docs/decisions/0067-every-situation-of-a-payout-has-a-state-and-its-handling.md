# 0067. Every situation of a payout has a state and its handling

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

A payout had three states, `UNCONFIRMED`, `PAID` and `REFUSED`. Every answer of the bank that was not a plain payment or a plain refusal stayed `UNCONFIRMED`, and decision [0058](0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md) left out a new request id after a refusal, a close by hand and any handling of a refusal whose money moved, because nothing could ask the bank without sending the transfer. Since [0062](0062-banking-service-asks-the-bank-about-a-transfer-without-sending-it.md) banking-service can. [#279](https://github.com/chrysaor/jaypay-rs/issues/279) asks that every situation of a payout have a state and its handling. The owner set three rules for it: no state only says that the answer is not known, a refusal carries its reason and a refusal whose money moved is told apart from one whose money did not, and an action of a person writes the reason code, the reason, the evidence and the operator in the transaction of the change and cannot be changed or deleted.

## Options

Only the one design of the issue was recorded: a state for each situation, with the handling the issue names.

## Decision

This replaces what 0058 left out.

| Situation | State | Handling |
| --- | --- | --- |
| The answer is lost | `UNCONFIRMED` | A run and Ask the bank again ask the bank and never send again. A transfer the bank holds no row of is sent under the same request id |
| The bank paid | `PAID` | The ledger confirms the payout, the payment becomes `SETTLED` |
| The bank processes it | `PROCESSING` | Each run asks again. `PayoutProcessingOverdue` after `PAYOUT_PROCESSING_ALERT_SECONDS` |
| The bank never received it | `NOT_SENT` | The run sends a new attempt under a new request id |
| Refused, no money moved | `REFUSED` | `refusal_code` and `refusal_message` are stored and listed. A person sends a new attempt |
| Refused, but the money moved | `PAID_DESPITE_REFUSAL` | Never sent again, the ledger confirms it and the payment becomes `SETTLED`. `PayoutPaidDespiteRefusal` and the list until a person acknowledges it |
| The ledger refuses the payout, the reasons of [0063](0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md) | `settlement_hold` of the payment | Once the cause is fixed, a person settles the payment again |
| Nobody could ask the bank for `PAYOUT_UNANSWERED_REVIEW_SECONDS` | `NEEDS_REVIEW` | A person closes it as paid, `CLOSED_AS_PAID`, or as not paid, `CLOSED_AS_NOT_PAID`, with evidence. The close asks the bank once more first, and an answer of the bank wins. A close as not paid then asks banking-service to cancel the transfer, and to close it as not paid when the bank does not answer the cancel, so that it is never sent again. A cancel that finds the money moved makes the payout follow the bank. The close keeps how it was made in `outcome`: `BANK_VOIDED`, `BANK_SAID_NOT_PAID` or `CLOSED_WITHOUT_THE_BANK` |
| A person closed it as not paid without the bank, and the bank paid it later | `CLOSED_BUT_PAID` | Every run asks the bank about a payout `CLOSED_WITHOUT_THE_BANK` without sending it. When the bank pays it, the answer of the bank wins over the close: no new attempt is sent for the payment, and a payment no new attempt paid is settled by it. A payment a new attempt already paid is paid twice, and the reconciliation of the merchant holds its payouts. `PayoutClosedButPaid` and the top of the list until a person acknowledges it with the reference of the evidence |

- A new attempt follows only `NOT_SENT`, `REFUSED` or `CLOSED_AS_NOT_PAID`. The attempt is inserted only while the attempt before it is in one of these states, so two runs or two persons make it once.
- A paid payment of a merchant that is switched off is listed and raises no alert: `PaidPaymentNotPaidOut` leaves out `MERCHANT_SWITCHED_OFF`.
- Every action uses the frame of 0058: `review_action`, `operator` or `admin`, the `X-JayPay-Staff` header, `reasonCode`, `reason` and `reference`.
- The refusal is stored in the new columns `payout.refusal_code` and `payout.refusal_message`, with `unanswered_since` and `acknowledged_at`, added by `0009_payout_states`. `0016_payout_closed_but_paid` adds `payout.closed_without_the_bank`, `payout.bank_answered_after_close_at` and `review_action.outcome`.
- A payout closed as not paid without the bank follows the rule of a remittance closed that way, `REFUNDED_BUT_PAID` of [0071](0071-a-person-closes-a-remittance-the-bank-does-not-settle-with-evidence.md), as the owner asked in [#279](https://github.com/chrysaor/jaypay-rs/issues/279).

## What we gave up

- A release before this one does not read the new states of `payout_status`. The columns are only added, so it runs on the schema, but it reads a payout in a new state as unknown.
- A payout closed as not paid is never sent again, but a bank that already holds the transfer and answers neither the inquiry nor the cancel can still pay it, and when the next attempt went out the merchant is paid twice. The runs find it, name it `CLOSED_BUT_PAID` and hold the merchant, but getting the second payout back is left to a person outside the system.
- An attempt that was stored but whose transfer never reached the bank when the bank paid the closed one is asked about and never sent, so it stays open until the bank answers for it.
- The bank simulator of banking-service forgets its transfers when it restarts and then answers that it never received them, so a payout sent before the restart can be sent again, as 0062 says.
- A new attempt by a person goes to the account of the refused attempt. A run sends to another account once the merchant registers it.

## When to decide again

- When the remittance and the top-up ask the bank the same way, [#280](https://github.com/chrysaor/jaypay-rs/issues/280).
- When two persons have to agree on a close, [#34](https://github.com/chrysaor/jaypay-rs/issues/34).

## Links

- [#279](https://github.com/chrysaor/jaypay-rs/issues/279)
- [0058](0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md)
- [0062](0062-banking-service-asks-the-bank-about-a-transfer-without-sending-it.md)
- [0063](0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md)
