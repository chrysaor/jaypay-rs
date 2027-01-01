# 0338. An open finding about a payout stops the payouts of its merchant from the next run

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

The check of the payments against the ledger finds a payout that differs between payment-service and the ledger, and stopped nothing: the merchant was paid again while a person looked. [#735](https://github.com/chrysaor/jaypay-rs/issues/735) asks that only the merchant with the problem is stopped. Decision [0174](archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) left the holds of payment-service outside the payout control until this issue. The owner approved the design on 2027-01-02. This record covers its first half. The stop by a reconciliation of the ledger still stops everybody and is narrowed later.

## Options

1. The pass that writes the finding stops the merchant. A pass that ends between the two leaves a finding without a stop, unless a second table keeps what is still to be sent.
2. payment-service refuses the merchant by itself, without a block. A grant does not see it, and a person finds no stop on the page.
3. Each run that pays the merchants compares the open findings with the open blocks of money-service, and opens and lifts what differs.

For the key of a command: the number of the finding, or the revision of the control the run read.

## Decision

Option 3.

- A finding of the kind `PAYOUT_WITHOUT_AN_ENTRY`, `ENTRY_OF_A_PAYOUT_NOT_MADE` or `PAYOUT_DIFFERS` that is open and not accepted stops a merchant. No other kind does.
- The block is one of `payout_block` with a fourth cause, `PAYMENT_CHECK`, for the scope of one merchant. It is enforced where the others are. There is no new table, state or alert.
- The merchants are that of the payment and that the ledger named. The second is the new column `payment_ledger_finding.ledger_merchant`. The first is read from `payment`, so a finding an instance of 0.23.0 writes has it too. When neither is known the block is of every merchant.
- A run first stops, then lifts, then pays. It pays no merchant whose finding it read, also when the stop was not answered. The next run asks again.
- The key is the revision of the control with the merchant or the block. The model `CheckStop` shows why the number of the finding is not enough: after an acceptance is withdrawn, the command of the same finding answers the old receipt and opens nothing.
- Two routes of their own carry the commands. money-service of 0.23.0 answers them 404. A field in the route of staff would be ignored there, and would open a stop of staff that no run lifts.
- The command keeps `payment-service` as its `staff` and the finding as its reference, so `payout_control_command` stays as it is. A lift by the check closes no block of another cause, and staff lift none of the check.
- An acceptance of such a finding lets a merchant be paid, so it asks for the role `settlement-manager` or `settlement-admin` beside `operator`. payment-service checks it under the lock of the finding, because only the row says which kind it is.

What changes in earlier decisions: [0174](archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) has four causes, and its Q6 is answered for the findings about a payout. In [0172](archive/0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md) a finding of payment-service now raises the revision of the control as one of the ledger does. [0171](archive/0.21.0/0171-a-reconciliation-of-the-ledger-names-the-scope-of-what-differs.md) keeps its rules for the block of the ledger.

## What we gave up

- The stop comes with the next run, within 5 minutes of the finding, and not with the finding.
- A person without both roles cannot accept a finding about a payout.
- Every run reads the payout control once more.

## When to decide again

When the time between a finding and its stop lets more money leave than the limits of a round allow, or when a person has to keep a merchant paid while a finding about its payout is open.

## Links

- [#735](https://github.com/chrysaor/jaypay-rs/issues/735)
- [Model](../models/settlement-gate/README.md)
