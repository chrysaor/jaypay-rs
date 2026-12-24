# 0232. A new database starts with the old top-ups retired, and money-service does not start on one that is not

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

[#831](https://github.com/chrysaor/jaypay-rs/issues/831) removes the code of the top-ups that money-service started, the sixth step of [#572](https://github.com/chrysaor/jaypay-rs/issues/572), which the owner moved to 0.22.0 on 2026-12-25. The issue names what has to come first: "A new database starts with the old top-ups retired, and money-service refuses to start on one whose retirement is not finished."

Decision [0170](archive/0.20.0/0170-money-service-retires-its-old-top-ups-once-under-a-record-and-wallet-service-certifies-its-copy-against-it.md) keeps the retirement as one row of `top_up_retirement`, which a person writes once with `POST /money/top-up-retirement`. Until now every new database was made with `top_up_admission` open and without that row. No CI run, smoke test or local stack retires anything, so each of them ran in the state the issue removes, and wallet-service read money-service for a copy that never finished. The column `method` of the row allowed `FRESH_INSTALL` since 0.20.0, and no code wrote it.

## Options

1. Remove the code and trust that every environment was retired by hand.
2. Let a switch of the environment say that a database is new.
3. The migration retires a database in which money-service started no top-up, and money-service reads the row before it starts.

## Decision

Option 3. Option 1 leaves a top-up of before without the code that ends it, and nothing would say so. Option 2 is the flag that 0170 refused for the retirement itself.

- Money migration `0083` locks the row of `top_up_admission` first, in a statement of its own, so it waits for a top-up that is being started, which holds the row `FOR SHARE`, and a top-up that comes later waits for the migration and is then refused with 409 `TOP_UPS_MOVED`.
- Its next statement closes the admission as `money-service` and writes the row of `top_up_retirement` with the method `FRESH_INSTALL` only when all of this holds: the admission is open, no retirement is kept, `wallet_change` holds no credit that is an old top-up by the rule of the drain of 0170, which is an `INCREASE` that is no refund, no move of a remittance and not opened by another service in `ledger_top_up_opened`. A request id that begins with `remittance-` is taken for a move of a remittance only when the credit ended and holds no money in `RECHARGE_SUSPENSE`, because a caller chooses the id of a top-up, and a remittance credits in one transaction and never holds. Besides, `outlast_saga` holds no row of the kind `recharge`, running or ended, `outlast_outbox` holds no step of the saga and no notice `wallet-recharged`, `outlast_deadline` holds no deadline of the saga, `approval_request` holds no resolution of a review, whatever its status, and `wallet_recharged_set_aside` is empty.
- The row says what the migration found: 0 old top-ups, 0 notices, the digest of the empty set of notices in both digest columns, and a note that there was nothing to retire. It invents no evidence of an operator.
- A database with any of those rows is left exactly as it is, also one whose admission a person closed and one a person retired.
- money-service reads the retirement and the drain in one snapshot after the checks of the schema and before it starts a worker or closes the admission. Without the row it ends with `OLD_TOP_UPS_NOT_RETIRED`, names what is left and the runbook of 0.21.0, and changes nothing. With the row and work of an old top-up left, it ends with `OLD_TOP_UP_WORK_AFTER_THE_RETIREMENT`. The migration step is not refused: it ends well and leaves such a database as it is.
- The check counts the ten counts of the drain that are of an old top-up and whether top-ups are admitted. It does not count `unknown`, the rows of a kind the release does not know, so that a kind a later release adds does not stop a start.
- money-service 0.21.0 runs on the resulting schema: it knows the method `FRESH_INSTALL`, answers the row in `GET /money/top-up-retirement` and its `retirementId` in the drain of `GET /money/old-top-ups`, and starts no top-up on it.

## What we gave up

- An environment that money-service started a top-up in has to be retired with 0.21.0 before the upgrade, also a local stack or a kind cluster that is kept. Its money-service does not start until then.
- A database in which a caller credited a wallet with `POST /money/increase` under a request id that is no move of a remittance is not born retired, because the drain counts such a credit as an old top-up.
- A database whose admission was closed by hand and that holds no old top-up is not born retired either. The person who closed it retires it with 0.21.0.
- Work of an old top-up that appears after the retirement stops money-service from starting, and no action settles it, as 0170 has it.
- The saga, its routes and its workers stay until the later parts of #831. The tests that run them set their database back to before the retirement.

## When to decide again

When the tables `top_up_admission` and `top_up_retirement` are removed, which takes the check with it, or when work of an old top-up appears after a retirement.

## Links

- [#831](https://github.com/chrysaor/jaypay-rs/issues/831), [#572](https://github.com/chrysaor/jaypay-rs/issues/572), [#748](https://github.com/chrysaor/jaypay-rs/issues/748)
- [0170](archive/0.20.0/0170-money-service-retires-its-old-top-ups-once-under-a-record-and-wallet-service-certifies-its-copy-against-it.md), [0210](0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md)
