# 0298. The bank compares the holder of a merchant account by its business number

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

A merchant is admitted with a bank account the bank confirmed, but nobody asked the bank whether the merchant holds it. `HOLDER_MISMATCH` was an answer only an ending of the simulated bank gave, decision [0276](0276-the-bank-confirms-an-account-where-it-is-registered-and-each-refusal-has-its-own-code.md). The payout account of a merchant, decision [0296](0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md), is designated only after its holder was compared.

## Options

1. Compare the name the bank answers with the name of the member. It also works for a person, but one company is written in several ways, so a strict comparison refuses the right account and a loose one takes a wrong one.
2. Send the business registration number and let the bank say whether that business holds the account.

## Decision

Option 2, for merchants only. The owner chose it on 2026-12-30.

payment-service sends the business number of the application as `holderBusinessNumber` of `POST /banking/info`, and banking-service hands it to the bank. The answer says `holderConfirmed`. payment-service admits only when it is `true`. A valid account without it is no answer, 503, because a banking-service that does not know the field ignores it and calls the account valid.

The simulated bank knows a holder only from the ending `-held-by-` of an account number. An account without it is held by whoever is asked about. A transfer names no holder and is not compared.

The number is in the body of the request, and in no log line, address or answer.

## What we gave up

- The funding account of a member is not compared. A person has no business number, and JayPay does not ask for a date of birth. That needs a decision about personal data of its own.
- An account in the name of the representative is refused, also for a business of one person when the bank knows the account by the person.
- The admission compares once. A merchant that registers another account later is not compared again until the payout account of [#1160](https://github.com/chrysaor/jaypay-rs/issues/1160) is there. Merchants admitted before this are compared when they get theirs.
- Admissions answer 503 while a payment-service of this release asks a banking-service from before it.

## When to decide again

When a real bank is connected and its answer about a holder is known, or when the holder of a funding account has to be compared.

## Links

- [#1087](https://github.com/chrysaor/jaypay-rs/issues/1087), [#1160](https://github.com/chrysaor/jaypay-rs/issues/1160)
- [The check](../api-contract.md#post-bankinginfo), [the endings of the simulated bank](../flow-states.md#bank-transfer)
