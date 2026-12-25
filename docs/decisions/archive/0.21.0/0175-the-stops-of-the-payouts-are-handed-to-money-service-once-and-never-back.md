# 0175. The stops of the payouts are handed to money-service once, and never back

## Release

0.21.0

## Status

accepted

## Context

Decision 0174 gives money-service the control row that a new payout entry reads, and leaves the stops in `payout_stop` of payment-service until a cutover. [#729](https://github.com/chrysaor/jaypay-rs/issues/729) hands them over in its third part.

The design of the handover was reviewed before any code on 2026-12-18. The review recommended three pull requests and named three blockers that keep the handover from being activated until each is built and tested:

- A worker of payment-service passes its last check, is suspended before the call of the bank, an admin pauses, waits and activates, and the worker wakes and sends. The timeout of the call never covered the time it was suspended, so no wait proves that nothing is on its way. A manual new attempt reaches the bank without a new ledger entry, and a repeat of a recorded entry answers before the gate of a new one.
- A reconciliation raises the revision of the control when it finds a mismatch, observes it again or closes a gap, so a proof that asks for a run that saw the current revision fails on the run's own change, and a proof that accepts any difference of one admits a command of somebody else.
- money-service commits the activation and payment-service dies before it records it. A second attempt must find the activation and must not import again.

The owner asked that the review be followed.

## Options

For whether a pause can be turned back:

- **A. A pause that an admin or a timeout ends by going back to `LEGACY`.** A stop that money-service already imported would then be decided by two services.
- **B. Only `LEGACY → CUTOVER → MONEY`, each step restartable.** The review recommended it: no timeout, no downgrade and no retry of an operator restores the authority of payment-service.

For what proves that nothing started before the pause is still on its way:

- **A. A wait of 60 seconds.** The review refused it as proof and kept it only as a buffer of operation.
- **B. A maintenance window: block the receiving routes, drain, retire the old executors.** Possible, and its evidence is a list of what ran, which misses a suspended job and a replaced pod.
- **C. Each effect is registered durably under the lock of the authority before it is sent, and the pause refuses new registrations.** The review called it the repeatable one: an open registration is resolved by evidence, and an expiry removes none.

For who pauses and activates:

- **A. The settlement manager, who stops and lifts.**
- **B. An admin, enforced on the server.** The review recommended it and asked that stop and lift stay with the settlement manager.

For the history of the closed blocks:

- **A. A screen in this change.**
- **B. Kept records and a tested query, the screen later.** The review accepted that the screen waits.

## Decision

**One row of payment-service, `payout_authority`, says who decides, and it moves only forward: `LEGACY`, `CUTOVER`, `MONEY`.**

- The pause and every stop and lift of payment-service lock that row, so a stop is in the frozen list or is refused. The pause freezes the open stops with their digest under one `cutover_id`.
- From the pause on, no new ledger entry of a payout and no new bank send starts, in a run, in an action of staff and in a repeat. Asking the bank and confirming a payout go on.
- A ledger entry and a bank send are each registered as a permit in `payout_effect_permit`, in the transaction that reads the authority, before the call. A permit is closed only by an answer of its receiver, at once or later under the same request id, by the bank holding the request, or by a person who names the evidence of what became of it. A timeout, a lease and time close none, and the activation waits while one is open.
- The activation runs in steps that each start again from what money-service kept: read the activation money-service keeps for this handover, import each frozen stop under `payment-stop-<stopId>`, ask for a reconciliation, activate, record. money-service proves the activation by a run whose three revisions say that nothing but the run itself changed the control. payment-service writes `MONEY` and the change record once, in one transaction, and a second attempt answers the first.
- An activation of another handover, digest or incarnation is adopted by nothing. The handover stops, and a person looks.
- In `MONEY` payment-service reads the control of money-service before it starts anything of a payout, and treats no answer, an answer it cannot read, a control that is not enforced and another incarnation as a stop. It never falls back to `payout_stop`, whose rows are history.
- A stop and a lift carry one `commandKey` for each thing a person means, from the screen through payment-service to money-service. A lift of staff names the block and the incarnation and revision that were read. A block of the ledger is lifted by a reconciliation, and an evidence gap by nobody.
- The screen shows the authority, every open cause and whether new payouts start, each by itself, and shows no all-clear in `CUTOVER`, with old evidence or without the control.
- The pause, the activation, the hold and the retirement of a permit are routed only to the realm role `settlement-admin`, above the settlement manager. The realm defines the role and gives it to no account: an admin of the realm gives it for a handover and takes it back. A hold keeps an activation from going on during an incident and starts nothing.
- The evidence of the ledger may be 300 seconds old at first, set at the activation. An alert warns at 150 seconds, and the scheduled runs are watched apart.
- A merge of any of the three pull requests activates nothing. Each environment is handed over by its own decision, by the runbook.

## What we gave up

- No way back. A fault after the handover is fixed forward, and 0.20.0 is not deployed again to an environment that was handed over.
- From the pause to the activation no new payout starts, and a pause that is left stays until a person ends it.
- A permit whose call ran into a timeout is retired by a person for a ledger entry, because no request reads from money-service whether it holds a payout entry.
- The handover has no screen. The requests are sent by hand with the token of the settlement site.
- The blocks that were closed are read by a query in the runbook, not on a screen.
- After a restore of money-service the new incarnation is adopted in payment-service by a statement in the database, kept by a row of `payout_authority_change`. No request does it.
- The reason `MERCHANT_PAYOUTS_STOPPED` of an unpaid payment follows the blocks of the last read of the control, so it is up to one settlement run behind.
- A payout that passed its permissions before a stop still reaches the bank, as decision 0174 says.

## When to decide again

- #731 adds the permission of a send and the dispatch fence. The permits of this record are then replaced by what money-service enforces.
- #733 fences the writers, so that an older instance stops being a rule of the runbook.
- The release after every environment was handed over removes `LEGACY` and `CUTOVER` and the requests of the handover, and a release after that the tables they used.
- A second restore of money-service, or a rehearsal that finds the statement of the adoption error-prone, asks for a request that adopts an incarnation.

## Links

- [#729](https://github.com/chrysaor/jaypay-rs/issues/729), [#743](https://github.com/chrysaor/jaypay-rs/pull/743), [#746](https://github.com/chrysaor/jaypay-rs/pull/746)
- [Decision 0172](0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md), [decision 0174](0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md)
- [The handover of the payout authority](../../../runbooks/payout-authority-cutover.md), [the payout stop](../../../runbooks/payout-stop.md), [a payout control after a recovery](../../../runbooks/payout-control-incarnation.md)
