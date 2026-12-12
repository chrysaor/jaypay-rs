# 0146. A payout keeps the fee it was checked against, outside its fingerprint

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

payment-service sends a payout to the ledger with the fee it still keeps of the payment, and a refund before the payout lowers that fee. Decision [0128](0128-a-command-to-the-ledger-is-recorded-with-a-fingerprint-of-its-payload.md) leaves the fee out of the fingerprint of the payout, so that a payout sent again after such a refund is still the same command. The ledger checks the fee against the debit of the payment and did not keep it, so the record of a payout did not say which fee it was checked against. #355 left the question to #359.

## Options

1. payment-service sends the fee it stored at the first attempt, and the fee joins the fingerprint.
2. The ledger keeps the fee it checked with the record of the command, outside the fingerprint.
3. Nothing is kept, and the fee is worked out from the fee revenue lines of the payment and of its refunds.

## Decision

Option 2, recommended in the conversation of 2026-12-12 and approved by the owner. The reasons given: the record of a command says what a payout was checked against, as the record kept for as long as the financial record should; a payout sent again after a refund stays the same command, which option 1 would break, because the old fee would no longer match the debit; and the change stays inside money-service.

- `ledger_command` has a column `checked`, `jsonb`, that holds the values a command was checked against and that are not in its fingerprint. Migration `0035_ledger_command_checked.sql` adds it, nullable.
- A payout writes `{"fee":<fee>}`. A payout sent without a fee writes nothing, because no fee was compared. The other commands write nothing there.
- Only the insert of the record writes it, so a repeat of the command does not change it, and a record of an earlier release stays without it.
- A repeat of a payout with another fee answers as the first did, as before.
- `GET /ledger/commands/{scope}/{businessId}` answers it as `checked`.

## What we gave up

- A payout recorded before this release has no `checked`. Its fee is worked out from the lines of the payment and its refunds, as before.
- The column is generic, so what each command keeps in it is written in the contract and not in the schema.

## When to decide again

When another command needs a value it was checked against in its record, it uses the same column, and when one of these values has to be compared on a repeat, it moves into the fingerprint with a new fingerprint version.

## Links

- [#359](https://github.com/chrysaor/jaypay-rs/issues/359), [#355](https://github.com/chrysaor/jaypay-rs/issues/355)
