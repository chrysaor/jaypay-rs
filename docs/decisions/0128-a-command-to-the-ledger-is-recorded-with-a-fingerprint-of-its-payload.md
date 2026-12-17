# 0128. A command to the ledger is recorded with a fingerprint of its payload

## Release

0.18.0

## Status

accepted

## Context

Decision [0087](archive/0051-0100/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) makes money-service the ledger, and [#355](https://github.com/chrysaor/jaypay-rs/issues/355) is its first step: a typed command for each change, recorded with the caller, the operation, the business id, a fingerprint of the payload, the result and the entries it wrote. The issue asks that a command that is repeated answers what it answered, that one whose payload changed is refused, and that a request id recorded by the schema before this one still answers its result. Its review adds that the record is kept as long as the financial records and that a void and a final refusal are recorded too.

Before this, a repeated request was compared with its `wallet_change` row: the member, the direction and the amount. A payment sent again under its request id for another merchant or with another fee, a debit sent again as a transfer to a bank account, and a refund sent again for another debit were all answered with the result of the first.

## Options

1. Add the missing fields to `wallet_change` and compare them.
2. One table of commands, `ledger_command`, with a fingerprint of the whole payload, next to `wallet_change`.

## Decision

Option 2, as the issue names it.

- The commands of a wallet are `TOP_UP`, `CREDIT`, `DEBIT_TO_BANK`, `TRANSFER_TO_BANK`, `PAYMENT`, `REFUND` and `REVERSAL`. The commands of the ledger alone are `PAYOUT`, `PAYOUT_CONFIRMATION`, `TRANSFER_CONFIRMATION`, `PAYMENT_REFUND`, `BANK_CLAIM_ANSWER`, `BANK_CLAIM_PAID_TWICE`, `BANK_CLAIM_RECOVERY`, `ADJUSTMENT` and `DIRECT_TOP_UP_SETTLEMENT`.
- A row is found by `(scope, business_id)`. The scope is `CHANGE` for a change of a wallet, `REVERSAL` for a void, because a void carries the request id of the change it voids, and the name of the operation for each command of the ledger alone. The business id of a payout and of its confirmation is the payment id, that of a refund of a payment, of an adjustment and of a settlement is the key of its entry, and that of the others is the request id of the transfer.
- The fingerprint is the SHA-256 of the operation, the business id and each field of the payload with its name, each with its length in front. The caller is not part of it. `fingerprint_version` is 1, and a row of another version is not compared.
- The row is written in the transaction of the change. A change that is recorded as refused, such as a debit over the balance, has a row with that result and no entry. A request that is turned away before anything is stored, such as one with an invalid amount, has none.
- A top-up has one row that follows its result, from the flow in money-service, and its entries are added as it is credited, held or released.
- A request whose request id has a `wallet_change` row and no command is answered as before, from that row. Nothing is written for it, so the fields this decision adds are not checked for an id of the earlier schema.
- The caller is what the request gives in `X-JayPay-Service`, and empty when it gives none. For a command a staff member sent it is `staff:` and the name of the staff member.
- The fee a payout is sent with is not in its fingerprint. The ledger checks it against the debit and does not record it, and payment-service sends what it still keeps of the fee, which a refund changes.
- A payout or a refund of a payment that is refused, such as a payout the debit does not back, stores nothing and has no row: the same request may be recorded later.
- No row is deleted. Nothing in the service removes one.

## What we gave up

- A caller that sent a request again with another merchant, fee or kind of debit got the first result and now gets 409. A refund sent under the request id of a credit that was refused is refused too.
- Two records say that a change happened, `wallet_change` and `ledger_command`, until a later step of 0087 removes one.
- A change of what a field of the payload looks like in the fingerprint needs a new version, and a row of the old version is then not compared.
- The caller is the name the request declares. It is not proven here.

## When to decide again

- When `wallet_change` stops being read: the command becomes the only record of a request id.
- When the commands are kept for a set time: #359 names what must stay.

## Links

- [#355](https://github.com/chrysaor/jaypay-rs/issues/355)
- [0087](archive/0051-0100/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md)
