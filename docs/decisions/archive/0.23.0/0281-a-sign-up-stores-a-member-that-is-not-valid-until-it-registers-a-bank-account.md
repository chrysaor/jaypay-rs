# 0281. A sign-up stores a member that is not valid until it registers a bank account

## Release

0.23.0

## Status

accepted

## Context

A sign-up stored every member as valid. A member without a bank account could receive a remittance and a payment, and send and pay with what it received, while a top-up alone asked for the account, [#1094](https://github.com/chrysaor/jaypay-rs/issues/1094). Money reached a wallet whose owner had named no account it came from or could go back to, and a merchant without an account was paid and then waited for a payout that could not be sent. The owner decided that the requirement is checked at the entrance: a member takes part in money only after it registered an account, [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095).

The flag `is_valid` of a member is what every service already asks before it accepts a request. A member becomes valid by the notice of a confirmed bank account, decision [0279](0279-a-member-becomes-valid-by-a-notice-of-a-confirmed-bank-account-and-by-no-edit.md), which a registration sends, decision [0280](0280-a-registration-tells-membership-service-and-a-job-tells-again-for-a-day.md).

## Options

- Keep the sign-up as it is and let each service ask banking-service for the account before it accepts a request. Every flow would get a second call and a second way to fail, and two answers that can disagree.
- Add a state of the member, such as `AWAITING_BANK_ACCOUNT`, beside the flag. It is one more state that every reader has to learn, for what the flag already says.
- Store a new member as not valid and leave the checks of the flows as they are.

## Decision

`POST /memberships` stores a new member with `is_valid` false and answers `valid` false. Nothing else is new: no state, no table, no error code and no branch that reads a version.

The checks that were there refuse the member at the request, before a row is written. A remittance answers 400 `INVALID_SENDER` or `INVALID_RECEIVER` and a payment or the approval of a checkout session 400 `INVALID_PAYER` or `INVALID_MERCHANT`, each before the remittance or the payment is stored and before money-service is called. A top-up answers 409 `BANK_ACCOUNT_NOT_REGISTERED` before the saga starts, as since #1094. The messages of the four `INVALID_` codes say that a member is valid once it has registered a bank account. After the registration the same request, with the same request id, is accepted, because a refusal stores nothing.

A request that is stored is not checked again. The same request that comes late answers what was stored, whatever the member is by then. A remittance whose receiver stops being valid after the debit ends `REFUNDED`, and money that comes back is taken whatever the state of the member, decision [0277](0277-the-ledger-takes-money-that-comes-back-whatever-the-state-of-the-member.md).

A sign-up that goes on with a member whose account was pending, `SIGN_UP_AGAIN`, replaces the name, the email, the address and the corporate flag and leaves `is_valid` as it is stored, and writes no `VALID` row. It answers the stored flag. This change touches the flag of no member that exists.

`GET /memberships/{membershipId}/name` and `GET /memberships/merchants` answer valid members only, as before, so a new member has no name for another member and is no merchant in the list until it registered an account.

The customer site leads a new member to the Bank account page after the first sign-in, shows on every page of a member that is not valid that a bank account starts it, and takes the notice away when the registration answers. The Send, Pay and checkout pages say to link an account when the member itself is refused.

The traffic generator registers the account of its merchant too, `make traffic` keeps its merchant without an account as a payment that is refused at the request, and the end-to-end tests register the account of the merchant.

## What we gave up

A member cannot receive money before it registered an account, so nobody can send money to a person who only signed up.

The members that 0.22.0 stored stay valid without an account until a later change of #1095 judges them. For that time two members without an account are treated differently by the release that stored them.

A member that is not valid and a member number that does not exist give the sender the same message, because the name of a member that is not valid is not shown.

banking-service cannot go back to 0.22.0 alone while membership-service stores new members as not valid: the registration of 0.22.0 refuses such a member, see [Limitations](../../../limitations.md#membership-service).

`POST /money/create-member-money`, which only services inside the network reach, still opens an empty wallet for any member number. No money enters that wallet while the member is not valid.

## When to decide again

When a member may receive before it has an account, for example a gift that waits for the receiver, the money needs a place to wait that is not the wallet of the receiver. When an account can be removed or lose its confirmation, the flag has to be taken back too, which nothing does yet.

## Links

- [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095)
- [Sign-up of a member](../../../flow-states.md#sign-up-of-a-member)
- [`POST /memberships`](../../../api-contract.md#post-memberships)
- [Limitations](../../../limitations.md#membership-service)
