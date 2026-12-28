# 0282. A merchant is a member that was admitted with a checked account

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

payment-service made a merchant of any corporate member without asking it anything. The first payment to it, the first checkout session of its key and a change of its terms by the staff each stored the row of `merchant`. None of the three looked at a bank account, so a merchant could take payments that nobody could pay out. The settlement then held each of them as `NO_BANK_ACCOUNT`, an alert fired after an hour, and a person had to find the merchant. The one fact that was missing was checked at the end of the flow and not where the merchant came in.

## Options

- Keep the three and refuse a payment to a merchant without an account. The check runs on every payment and asks banking-service each time.
- Let the staff review each application, with the states applied, approved and refused.
- Admit a member once, by a request of its own that the server checks and decides at once.

## Decision

A merchant is a member with a row of `merchant` and a row of `merchant_admission`. `PUT /merchants/{merchantId}/admission` is the only place that makes one. It takes the business registration number, the name of the representative and the acceptance of the terms, and the server admits or refuses at once. There is no state between: a refusal stores nothing and writes one log line.

The server checks, in this order: an admission that is stored already, the member at membership-service, which must be valid and corporate, the current account at banking-service, and that account at the bank through `POST /banking/info`. A member without a current account is refused with `NO_BANK_ACCOUNT`, and an account the bank refuses with the code the registration of an account answers, see [0276](0276-the-bank-confirms-an-account-where-it-is-registered-and-each-refusal-has-its-own-code.md). A neighbour that does not answer, an answer without a registration id and a refusal code this version does not know are no answer: 503, nothing stored, and the same request is sent again.

The admission is written in one transaction: the row of `merchant` and its two `ENROLLED` rows of `merchant_term_change` when the member has none, and the row of `merchant_admission`. The primary key decides between two requests for one member, and a unique constraint on the business number between two members. The same request again answers what is stored and writes nothing. Another business number or representative for an admitted member is refused, because an admission is not changed.

A payment, a checkout session, a change of the terms, an API key and the reads of a merchant take a member only when both rows exist. A payment and a session never ask banking-service. The automatic record of the first payment, of the first session and of a change of the terms is gone.

Migration 0064 of payment-service adds the table and admits nobody. A merchant of before applies like a new one and keeps its row of `merchant`, its fee rate and its history.

The business number is ten digits whose last is a check digit. The tax office publishes the shape, not the formula, so the formula is the one in common use: the first nine digits times 1, 3, 7, 1, 3, 7, 1, 3 and 5, plus the tens of the ninth times five, and the check digit brings the sum to a multiple of ten. The tests and the tools make numbers of the tax office 000, which does not exist, so none belongs to a company.

The name of the representative is personal data. It is stored, shown to the merchant itself and to the staff, and written to no log line, span or event.

With 0.22.0 in the same environment: payment-service of 0.22.0 runs on the schema and still stores a row of `merchant` at a first payment. This release reads such a member as no merchant until it is admitted, and refuses a payment to it that 0.22.0 would take.

## What we gave up

- Nobody at JayPay looks at an application. The number is checked for its shape only, not with the tax office, and the representative is not checked at all.
- The merchants of before stop taking payments at the upgrade until each applies. Nothing admits them for them, because the facts an admission states are theirs to state.
- A paid payment of a merchant that was not admitted is still paid out by this change, as before. The settlement reads only admitted merchants in the change that follows, which also removes `NO_BANK_ACCOUNT`.
- An admission cannot be changed or withdrawn. A merchant is switched off with its status.
- The account is checked once. A merchant may register another account later, and banking-service chooses the account of each payout, see [0278](0278-banking-service-chooses-the-account-of-a-payout.md).

## When to decide again

When an application must wait for a person, when the number is checked with the tax office, or when a merchant must change what it stated.

## Links

- [#1093](https://github.com/chrysaor/jaypay-rs/issues/1093)
- [The admission](../api-contract.md#put-merchantsmerchantidadmission)
