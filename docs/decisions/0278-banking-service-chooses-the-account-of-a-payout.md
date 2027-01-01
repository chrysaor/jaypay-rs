# 0278. banking-service chooses the account of a payout

## Release

0.23.0 (unreleased)

## Status

accepted, one attempt for one payment superseded by [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md), an attempt that keeps its account whatever comes and the current account of the member as the account of a payout superseded by [0296](0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md)

## Context

Three places decided where the money of a merchant goes. `GET /banking/account/{membershipId}` answered the registration with the greatest id of the instance that was asked, and ids come in blocks of 50 for each instance, so two instances could answer two accounts for one member. payment-service read that answer, held a payment as `BANK_ACCOUNT_NOT_VALID` when the account was not valid, and sent the id of the registration with the preparation of a payout. banking-service compared that id with the greatest id and with the last change of the member, and checked again that the account was valid, had a bank name and a number and was not the company account. [0276](0276-the-bank-confirms-an-account-where-it-is-registered-and-each-refusal-has-its-own-code.md) made the registration store only an account the bank confirmed, and left these guards for the rows of before.

## Options

- Keep the account in the request and keep the comparisons.
- Let payment-service choose and banking-service follow.
- Let banking-service choose from one definition, and send no account.

## Decision

The current account of a member is the registration that the last row of `bank_account_change` of the member names. It is a current account only when it is valid and is not the company account. Otherwise the member has no current account, and no earlier registration takes its place. The read of an account, the top-up, the settlement and the payout use this one definition, so every instance answers the same account. A registration records the account of the last change as the one it replaces, and no longer the greatest id.

`POST /banking/payouts/prepare` takes no account. The statement that inserts the attempt reads the current account under the lock of the member, so a registration that overlaps a preparation comes before or after it, and the attempt has one account. An attempt keeps its account. A repeat compares the payment, the merchant, the amount, the currency, the key, the control incarnation and the obligation revision, and not the account. A payment still has at most one attempt, as [0272](0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md) says. This replaces two sentences: in [0204](archive/0.22.0/0204-banking-keeps-the-first-payout-attempt.md), that the greatest id and the last change must agree with the requested registration, and in 0272, that the account is a term of the request.

Migration 0024 of banking-service marks every registration that no payout may use as not valid: the company account, and a row without a bank name or a number. It writes one `SYSTEM` change, `REGISTERED_BEFORE_THE_CHANGE_RECORDS`, for each member that has registrations and no change, to the registration with the greatest id, which is the one the read answered before. The number of such a change is the negative id of its registration, so it sorts before every change a running instance records and the migration takes no lock on the table. The guards of 0276 for the rows of before are gone from the payout.

payment-service reads an account that is not valid as no account. The hold and the reason `BANK_ACCOUNT_NOT_VALID` are gone, and migration 0063 of payment-service moves the stored value to `NO_BANK_ACCOUNT`.

With 0.22.0 in the same environment: banking-service still sends `linkedStatusIsValid`, which payment-service of 0.22.0 reads. A preparation of payment-service of 0.22.0 names an account and gets 400 from this release, and one of this release lacks the account that banking-service of 0.22.0 requires and gets 400 too, so no attempt starts until both run this release, and the next run sends the preparation again. payment-service of 0.22.0 can write `BANK_ACCOUNT_NOT_VALID` again, and this release reads and clears it as `NO_BANK_ACCOUNT`.

## What we gave up

- A payout stays bound to the account of its attempt after the merchant registered another. Nothing binds it again, as in 0272.
- banking-service of 0.22.0 can still register the company account after the migration ran, so the definition keeps the comparison with the company account in one place. The value `BANK_ACCOUNT_NOT_VALID` is still read. `payout_preparation.account_id` of payment-service is still written at the claim, with the registration payment-service read, because payment-service of 0.22.0 reads it. It decides nothing. All three go in 0.24.0.
- With `PAYMENT_PREPARE_PAYOUTS=true`, a merchant can register another account between the read of payment-service and the attempt. payment-service then holds the account it read and the ledger the one that was paid. If payment-service goes back to 0.22.0 before it recorded the outcome, that release compares the two and does not record it. The payout is paid once and stays unrecorded in payment-service until this release runs again. The switch is off in every environment, and turning it on needs its own approval, which takes this into account.
- A member whose last registration was marked has no account until it registers one, even when an earlier registration was good.

## When to decide again

When a payout must follow a change of the account, or when 0.22.0 can no longer run beside this release and the three leftovers are removed.

## Links

- [#1087](https://github.com/chrysaor/jaypay-rs/issues/1087)
- [The current account](../api-contract.md#get-bankingaccountmembershipid) and [the preparation](../api-contract.md#post-bankingpayout-batchesprepare)
