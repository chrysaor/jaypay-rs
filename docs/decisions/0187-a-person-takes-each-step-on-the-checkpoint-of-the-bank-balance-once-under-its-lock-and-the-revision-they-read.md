# 0187. A person takes each step on the checkpoint of the bank balance once, under its lock and the revision they read

## Release

0.21.0

## Status

accepted

## Context

Decision [0186](0186-a-quarantined-checkpoint-of-the-bank-balance-is-repaired-from-its-earliest-wrong-step-and-its-state-keeps-facts.md) repairs a quarantined checkpoint up to a candidate that two equal reads confirm, keeps a finding unsettled until an event closes it, stops the history when the writer of the ledger changes, and writes an obligation for a chain that a new generation leaves. Each of them then waits for a person. The reviewed design of PR D of [#679](https://github.com/chrysaor/jaypay-rs/issues/679), D3, settled who takes those steps and how, in D-Q3, D-Q5 and D-Q6. This record keeps what PR D-2 carries out.

## Options

For who may take a step, decision D-Q6 and section 4.0 of the design:

1. Leave the check to the gateway, as the reads of the admin console do.
2. Check it in money-service, from the role and the groups the gateway sets from the token.

We chose 2. D-2 is the first place a person changes the head, and a direct call cannot be trusted to carry the roles. The approval of a confirmed candidate needs `settlement-manager`, who resolves a difference today. Accepting a line, disposing of reads that differ, restarting a history and ending an obligation need `settlement-admin` of decision [0175](0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md). No second approver. Decision [0189](0189-the-steps-on-the-checkpoint-of-the-bank-balance-are-granted-by-the-roles-of-the-admin-console.md) replaced these roles with those of the admin console.

For a finding, decision D-Q5:

1. One event that closes it.
2. Events: `REPORTED` leaves it open, `ACCEPTED_AS_POSTED` closes it and queues a recount.

We chose 2. The journal decides what is counted, and a person decides whether the evidence restores trust, so every line is counted whatever the event. Two reads that differ get a disposition and a fresh pair from the root, and neither read is used.

## Decision

- Five endpoints of money-service take the steps: the approval of a candidate, the events of findings, the disposition of reads that differ, the restart of a stopped history and the end of an obligation. Each takes the lock of the comparison and reads the activation first, then its receipt in `bank_balance_checkpoint_request`, and only then tests the state, in one transaction that writes nothing to the journal or to a statement of the bank.
- The receipt keeps the request id, the person, the step, the target, the revision sent, the reason, a digest of the body and the answer. The same request again answers by its receipt, also after its own success moved the revision, and the same id with anything else different is refused. A new request against a revision that moved is refused and writes nothing.
- An approval writes a rebuilt root at the boundary of the head with the vector of the candidate, makes it the head, clears the quarantine and leaves it unverified with the verification owed, D-Q3, and writes the replacement and the recount of the days from the earliest wrong step on.
- An acceptance of findings queues the recount of every completed day whose cut-off is after the earliest entry of the batch. The worker `recount-bank-balance` reads each day of a recount in one snapshot outside the lock, and under the lock writes the next accepted basis, a revision when the total differs, and the progress, only while the basis and the work are still the ones it read. A day with a line unsettled or unseen before its cut-off waits.
- A restart retires the generation, clears the head, the quarantine and the stop, supersedes an open repair and writes the obligation `ABANDONED_HISTORY` for the chain left. The next comparison that can read the writer builds a new root on a new generation. Ending that obligation ends the open late and recount works of the retired generation, and none of the current one.

## What we gave up

- No second approver: one `settlement-manager` replaces the head.
- A request of more than 100 findings is refused whole, so a large incident takes several requests.
- The admin console takes the steps only from D-3. Until then they are called through the gateway of the admin console with no screen.

## When to decide again

When the console of D-3 shows a step a person needs that is not here, and at the activation in C2.

## Links

- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
- [Decision 0189](0189-the-steps-on-the-checkpoint-of-the-bank-balance-are-granted-by-the-roles-of-the-admin-console.md)
- [Decision 0186](0186-a-quarantined-checkpoint-of-the-bank-balance-is-repaired-from-its-earliest-wrong-step-and-its-state-keeps-facts.md)
