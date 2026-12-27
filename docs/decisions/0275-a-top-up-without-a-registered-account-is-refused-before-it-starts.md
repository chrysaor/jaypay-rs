# 0275. A top-up without a registered account is refused before it starts

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

`POST /money/increase-eda` reads the registered account of the member before it stores anything. When there was none, it still stored a top-up and a saga, voided the `requestId` on the ledger and ended as `Failed(NoBankAccount)`. The member was answered `0`, as for a top-up that runs, and the `requestId` was used up.

The owner asked for the refusal and for the states it makes needless to go. 0.22.0 stored the word `NoBankAccount` in three places: the stage `Voiding` of a saga that waits for the ledger, the stage `Failed` of one that ended, and the message in `outlast_outbox` that asks the ledger for the void. An instance of 0.22.0 beside this release keeps writing them. A release that does not know the word cannot read such a row: a repeat answers 503, so does the whole list of the member, the check against the ledger cannot compare the top-up, and a waiting void is sent for ever.

## Options

For the rows of 0.22.0:

- Keep the failure `NoBankAccount` for reading. Every branch over the failures keeps a case that nothing new reaches.
- Rewrite the rows in a migration of this release. An instance of 0.22.0 writes new ones after the migration ran, so this release still has to read the word, and the next release has to rewrite again.
- Read the word as `BankAccountNotConfirmed`, a failure 0.22.0 knows too, and rewrite the rows in the release after, when no instance writes the word any more.

## Decision

- A member without a registered account is refused with 409 `BANK_ACCOUNT_NOT_REGISTERED`, and nothing is stored. The same request starts the top-up once an account is registered.
- Before it refuses, the request looks for its `requestId` once more, so it answers the top-up when another instance started it in the meantime.
- Only 404 `BANK_ACCOUNT_NOT_FOUND`, or an account without a number, means no account. Another 404 is no answer and stays 503.
- `NoBankAccount` is gone from the code but for one alias on `Failure::BankAccountNotConfirmed`. Both failures void the same way, are listed as `FAILED` and are judged alike by the check against the ledger. There is no migration in this release.

## What we gave up

- A stored row keeps the word until 0.24.0. The order of such a top-up has an empty account number, which still tells it from one whose account the bank did not confirm.
- A void that 0.22.0 asked for and this release carries also tells event-flow-service `RECHARGE_FAILED` with "The bank did not confirm the account", after the `RECHARGE_REQUESTED` that 0.22.0 told as failed.
- While both releases run, a request that reaches an instance of 0.22.0 is still started and fails, and its `requestId` stays used.

## When to decide again

In 0.24.0, whose rollout has no instance of 0.22.0 beside it: a migration of wallet-service rewrites the word in `outlast_saga` and `outlast_outbox`, and the alias and the test `a_top_up_0_22_0_started_without_an_account_is_voided_to_its_end_and_stays_readable` go in the same release.

## Links

- Issue [#1094](https://github.com/chrysaor/jaypay-rs/issues/1094)
- Decision [0166](archive/0.20.0/0166-a-settlement-run-skips-a-merchant-whose-account-is-not-answered-and-goes-on.md)
