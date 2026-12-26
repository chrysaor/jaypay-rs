# 0252. The code kept for 0.21.0 is gone, and a database that was not handed over is refused before its tables are dropped

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

0.22.0 kept code, routes and settings so that it could run beside 0.21.0 and take over from it. 0.23.0 is upgraded to from 0.22.0 only. Migration 0057 of payment-service drops the receipt and the trigger that 0.21.0 needs to end the handover of the payout stops, so a refusal after it comes too late ([#963](https://github.com/chrysaor/jaypay-rs/issues/963)).

wallet-service 0.22.0 starts a top-up only on a database that is certified, and asks money-service at `/money/old-top-ups` until it is. 0.23.0 no longer has that route, so a database that 0.23.0 made could not start a top-up after wallet-service went back to 0.22.0.

## Options

- Refuse in a later migration. 0.21.0 could no longer finish the handover by then.
- Edit 0057, which is on `main`.
- Bring the schema to that of 0.22.0, refuse, and only then run the migrations of 0.23.0.

For the wallet: certify every database, refuse one that is not certified, or certify only one that never held a top-up.

## Decision

- payment-service migrates to 0055, the last migration of 0.22.0, and refuses with `REFUND_LINE_NOT_TURNED`, `HANDOVER_NOT_ENDED` or `NOT_HANDED_OVER`. Only a database that passes gets the rest.
- money-service keeps one check at its start, `OLD_TOP_UPS_NOT_RETIRED`. A top-up that 0.21.0 left could hold money of a member that no code ends.
- Migration 0014 of wallet-service certifies a database without a top-up, a copy or a comparison, under the nil id. A copied database is not certified, that record would be false.
- wallet-service no longer waits for the certificate. Whether an id is used is asked at `GET /ledger/request-ids/{requestId}`, and the claim of [0250](0250-claim-a-top-up-before-charging-the-bank.md) decides before the bank is charged. [0250](0250-claim-a-top-up-before-charging-the-bank.md) kept `GET /money/old-top-ups` for older images. It is gone, and the owner check reads the same route: an id that is only claimed or was voided owns no charge.
- A refund sent the earlier way stays withheld, and so does the condition that keeps its quote. [0214](archive/0.22.0/0214-payment-service-sends-a-refund-only-by-the-ledger-and-does-not-start-on-a-database-that-was-not-turned-to-it.md) planned to remove the condition in 0.23.0, but 0.22.0 can have started on a database with such a refund and no release ends one.
- The seven tables stay until 0.24.0, because 0.22.0 reads them.

## What we gave up

- A database that was copied and never certified starts new top-ups, where 0.22.0 answered 503. The list of a member can miss an old top-up there.
- A restored database that names its old top-ups retired and still holds work of them starts without a word.
- wallet-service and money-service go back to 0.22.0 together. wallet-service 0.22.0 beside money-service 0.23.0 cannot tell whose an unknown id is.

## When to decide again

In 0.24.0, before `top_up_retirement` is dropped: a database without its row has to be refused first.

## Links

[#963](https://github.com/chrysaor/jaypay-rs/issues/963)
