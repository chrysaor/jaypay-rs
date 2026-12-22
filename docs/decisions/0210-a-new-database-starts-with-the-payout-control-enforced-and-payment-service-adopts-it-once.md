# 0210. A new database starts with the payout control enforced and payment-service adopts it once

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

[#748](https://github.com/chrysaor/jaypay-rs/issues/748) removes the path of the payout stops from before the handover of [0175](archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md). The issue names what has to come first: "A new database starts with the authority `MONEY` and the activation of its money-service, without a handover", because "today a new database starts as `LEGACY`". Nothing in CI, the smoke test or the local stack runs the handover, so every automated test and every new stack ran the path that the issue removes.

Two rows have to agree. payment-service starts a payout only when the control it reads enforces and carries the incarnation it keeps in `payout_authority.activation`. money-service enforces when `payout_control.enforced_since` is set. A migration of payment-service cannot know the incarnation of money-service.

The owner confirmed that no database and no snapshot of JayPay is left on AWS. Whether a local volume or a kind cluster of before is kept or made again is not confirmed.

## Options

1. Both migrations turn an empty database: money-service enforces, payment-service becomes `MONEY` with an empty incarnation. A stack with top-ups and no payment would then be `MONEY` beside a control that does not enforce, and the handover of 0.21.0 answers such a row as handed over, so nothing moves it.
2. The migration of money-service enforces the control of a database nobody used, and payment-service adopts that control the first time it reads it, once.
3. A release turns any database whose state allows it, also one that was used before the handover. The issue asks for one path, and 0175 moves an environment only by its own decision.

## Decision

Option 2. The owner confirmed the choices below on 2026-12-23. Adopting by itself beside a money-service that started enforced also holds for a database of payment-service that was made again. That suits a development stack and could hide the loss of that database in production, so it is decided again before a production environment exists.

- **Birth in money-service.** Migration 0070 takes the lock that a new payout entry and a stop take, then the row of the control, and in a later statement sets `enforced_since` and 300 seconds for `evidence_max_age_seconds` only when the control was never enforced, its revision is the first one, and there is no reconciliation run, no entry in the journal, no block and no command of the control. 300 seconds is what 0175 starts a handover with. No row of `payout_control_activation` is written: no handover happened. A database that fails one condition keeps its row as it is.
- **Adoption in payment-service.** A database of payment-service that never decided a payout, which is the state `LEGACY` with no row in `payout_stop`, `payout_effect_permit`, `payout_authority_change` and `payout`, asks money-service for the control at its start and before each run, stop, lift, manual action and read of the stop. It adopts the control only when it enforces and answers no activation of a handover. The adoption locks the row of the authority, reads the four tables again in the next statement, writes the row as `MONEY` and one `INCARNATION_ADOPTED` in `payout_authority_change` by `payment-service`, with `from` null. Two instances write one row.
- **Closed until then.** While such a database has adopted nothing, a run ends as `CONTROL_UNREAD`, a manual action and a stop answer 503 `PAYOUT_CONTROL_NOT_READ`, and the read of the stop says that the control was not read. This holds when money-service does not answer, does not enforce, or was enforced by a handover of another database.
- **A database that decided a payout** keeps the state it has and the path of before the handover. This release changes nothing for it, and refusing to start on it is a later change of #748.
- **Readable by 0.21.0.** The row keeps every field 0.21.0 reads under `MONEY`: a new `cutover_id`, an empty `source` with its digest, the environment `new-database`, and in `activation` the incarnation, the revision of the control and `runId` 0, which says that no run of a handover exists.
- **A second incarnation** is not adopted by itself. It stays the statement of [the recovery](../runbooks/payout-control-incarnation.md).

## What we gave up

- A database of payment-service that never decided a payout beside a money-service that was used and never handed over pays nothing after this release until it is handed over. Before, it paid out by the path of before the handover. It is closed and logged at `ERROR`, not turned.
- A stop is refused while nothing is adopted. Nothing is paid then either.
- The migration judges exactly what the lock of the control orders: a payout entry, a stop, a lift, an import and an activation. A top-up or a payment that commits while the migration runs, in a database younger than its first reconciliation, is not seen, and that database is enforced. It never recorded a payout or a stop.
- payment-service of 0.21.0 on a new database before the adoption pays by the path of before the handover and leaves permits, and then nothing adopts the control. Getting out of it is a statement in the database.
- A new stack starts no payout before the first reconciliation of money-service completes, up to a minute.
- No binary of 0.21.0 was run on an adopted row. A test holds the list of fields.

## When to decide again

Before a production environment exists: whether a database of payment-service that was made again may adopt the control by itself. When #748 removes the states of before the handover, with the request that adopts an incarnation, which the issue lists under what to decide. In 0.23.0, when the columns of the cutover go and `runId` 0 with them.

## Links

- [#748](https://github.com/chrysaor/jaypay-rs/issues/748), [#729](https://github.com/chrysaor/jaypay-rs/issues/729)
- [0174](archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md), [0175](archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md)
