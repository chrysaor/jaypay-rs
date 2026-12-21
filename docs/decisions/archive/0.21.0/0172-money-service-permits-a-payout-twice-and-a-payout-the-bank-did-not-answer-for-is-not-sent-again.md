# 0172. money-service permits a payout twice, and a payout the bank did not answer for is not sent again

## Release

0.21.0

## Status

accepted

## Context

A mismatch of the ledger stops the payouts to merchants, see [decision 0171](0171-a-reconciliation-of-the-ledger-names-the-scope-of-what-differs.md). The stop and its lift were kept by payment-service, which read the reconciliation of money-service over HTTP. The reviews of [#725](https://github.com/chrysaor/jaypay-rs/pull/725) and [#726](https://github.com/chrysaor/jaypay-rs/pull/726) kept finding gaps of one kind: which of two things happened first. Ten were listed, and closing one opened the next.

The owner asked for the cause instead of an eleventh fix, and for a check of every case at once. The review that followed read the code of both pull requests, modelled the rules in TLA+ and ran them on PostgreSQL with two connections. It found four causes:

- **Four moments were taken for one.** A reconciliation gets its number, reads its snapshot, finishes, and is used by payment-service. The lift compared numbers, and a clean run with the larger number can have read the older snapshot.
- **The decision and the fact are in two databases.** payment-service decided that a payout may go, and money-service wrote it. Nothing held between the check and the write, so a stop committed after the check stopped nothing.
- **A reconciliation finds a mismatch after it happened.** It was used as the gate before a payout, and a settlement run read it once and then paid every merchant.
- **Time stood in for evidence.** A proof was accepted for 15 seconds, and a transfer without an answer was sent again after a close by a staff member.

The review also found a path of release 0.20.0 that pays one obligation twice. A staff member can close a payout as not paid without an answer of the bank, the closed payout takes a new attempt with a new key, and the bank can still carry out the first. The bank applies each key once, and that does not prevent two transfers with two keys. The inquiry of the settlement run also sends when banking-service answers that it holds no transfer.

The models and what each showed are in [`docs/models/settlement-gate/`](../../../models/settlement-gate/README.md).

## Options

For who permits a payout:

- **Repair the gate of payment-service.** Keep the stop in payment-service and close each gap as it is found.
- **Pass the snapshot of the reconciliation to payment-service.** It can then tell whether a run saw a finding.
- **money-service checks the stop when it writes the payout entry.** The check and the write are one transaction.
- **money-service checks the stop at the entry and again at the permission to send.** banking-service sends only on a permission that money-service committed.
- **One process for payments, the ledger and the bank.**

For a transfer the bank did not answer for:

- **Send again after a time, or after a staff member closes it.**
- **Never start a second transfer while the first may still move money.**

For what a mismatch stops:

- **Every payout,** until a clean reconciliation.
- **The payouts of the merchants that differ,** from the start.

## Decision

money-service permits a payout twice, each time in its own database, and a payout whose result at the bank is not proven is not sent again.

**Who owns what.** payment-service keeps the payments, the requests of members and merchants, and the candidates of a settlement. It cannot make the permission to pay. money-service keeps the ledger, the obligation of each payout, the line between a refund before and after the payout, the reasons for a stop, the permission of each attempt, the limits and the entry that confirms. banking-service keeps the bank account of the merchant, the request keys, the evidence of the bank and the calls to the bank.

**Four steps of a payout.** P0, payment-service names a candidate. P1, money-service writes the payout entry and the obligation. P2, money-service permits one attempt to be sent. P3, money-service confirms on evidence of the bank. P1 and P2 each check the stop in the transaction that commits them. A payout recorded before a stop is not sent after it.

**One control row.** money-service keeps one row that always exists, with a revision. A payout locks it shared. A stop, a new finding, a correction and a lift lock it exclusive and raise the revision in the same commit. A lock on rows that may not exist protects nothing, so the row is never deleted.

**A lift compares revisions, not numbers or times.** A reconciliation reads the revision in the snapshot that reads the ledger. A lift holds when the clean run read the revision that the locked row still has. Every change that matters raised it, so an equal revision means that nothing came between. The order of run numbers and the age of a request decide nothing. Time only bounds how long a request waits.

**A cause for each stop.** A stop of a staff member, a mismatch of the ledger and a gap in the evidence are separate records of one scope. Each is lifted by its own proof, and lifting one closes no other. A reconciliation that failed or was abandoned leaves a gap that blocks until a new run finishes. While a reconciliation that decides payouts runs, P1 and P2 wait, and one such run is active at a time.

**No second transfer without a fence.** A new request key is issued only on evidence that the earlier attempt moved nothing and can never be carried out. A timeout, an inquiry that found nothing and a close by a staff member are not that evidence. A close by a staff member records a case, not a fact of the bank. An inquiry never sends. The permission of P2 is given once: the first commit answers that it is granted now, and every repeat may only inquire.

**Evidence goes on under a stop.** Inquiries, the intake of what the bank reports and the entry that confirms a proven movement run while payouts are stopped.

**Everything stops first.** A mismatch or a gap in the evidence holds every payout. Stops by merchant are turned on last, after the limits are measured.

**A limit bounds what no gate prevents.** A clean read from before the damage can finish first after it, and a payout can be permitted between the damage and its finding. A limit of count and amount per currency bounds what is paid between two verifications and what is unresolved at once. No approved figure means a limit of 0.

**The models are part of the gate.** `make verify STEPS=models` checks 23 cases. A rule that was refused has to keep failing. A counterexample found later is added to a model, then to a test of the code.

These hold for the code, and each issue names the tests of its part:

| | What holds |
|---|---|
| I1 lift | The clean snapshot behind a lift saw every finding and correction of its target, and nothing that matters changed until the lift committed. The target, the policy and the incarnation of the proof match. |
| I2 stop | While a cause is open, no new P1 and no new P2 commits in its scope. A payout permitted earlier that arrives late is followed apart. |
| I3 what was seen | A finding and its block are stored in one commit. A run that died before it stored its result leaves its start and a gap that blocks. |
| I4 before the finding | The first read that finishes after the damage is not a boundary. Count and amount limits bound what is paid before a finding and what is unresolved. |
| I5 progress | When the damage ends, the bank answers and staff act, a lift and a payout are reachable. When the bank never answers, what is promised is a case that is handed on. |
| I6 obligation | One payment is paid out of one debit once, and at most one attempt that evidence has not excluded exists at a time. When the bank breaks its contract, every movement is kept and handled as an incident. |
| I7 money | The entries of each currency sum to 0, and balances, holds, debits, offsets and refunds agree. A movement is confirmed once, and a return is its own reversal. |
| I8 scope | The stops of staff, of the ledger and of missing evidence are enforced together. A scope that is not known is everything. |
| I9 repeats | An entry, a permission, a limit, evidence and a message applied twice under one key have the effect of once. The first answer of a permission is not replayed. |
| I10 migration | No older release, manual step, batch, restore or tool goes around the permission and the one sender. |

The work is split over two releases: [#728](https://github.com/chrysaor/jaypay-rs/issues/728), [#729](https://github.com/chrysaor/jaypay-rs/issues/729) and [#730](https://github.com/chrysaor/jaypay-rs/issues/730) in 0.21.0, then [#731](https://github.com/chrysaor/jaypay-rs/issues/731), [#732](https://github.com/chrysaor/jaypay-rs/issues/732), [#733](https://github.com/chrysaor/jaypay-rs/issues/733), [#734](https://github.com/chrysaor/jaypay-rs/issues/734) and [#735](https://github.com/chrysaor/jaypay-rs/issues/735) in 0.22.0. #728 comes first, because its path is in a release that is out. #726 is not merged as it is: [#729](https://github.com/chrysaor/jaypay-rs/issues/729) replaces its lift.

## What we gave up

- **Speed.** The owner put the architecture before the schedule. Both releases hold this work, and what they held before moved one release later.
- **A payout when money-service does not answer.** A new send waits for the permission.
- **Paying the merchants that do not differ.** Until stops by merchant are turned on, one mismatch holds everyone.
- **Sending again on our own.** A transfer that was in fact never sent waits for evidence too, with an owner and a time by which it is handled.
- **A staff member who settles what the bank did.** Staff ask for a stop, an inquiry, a correction and a lift, and cannot write a fact of the bank.
- **A settlement run without a bound.**
- **Repairing the gate of payment-service.** The order of ids and clocks, a failure in the middle and two databases stay as they are.
- **The snapshot passed to payment-service as the gate.** It tells whether a finding was seen, and not whether a stop came between the comparison and the payout. It stays for audits.
- **One process.** The silence of the bank stays whatever is merged, so it is weighed only if the calls between the services are measured as a problem.
- **A proof of the code.** The models are small and apart from the services. They prove neither the services together nor that nothing deadlocks. A payout permitted before a stop can still arrive after it, and only a contract with the bank to cancel or block prevents that.

## When to decide again

- The calls for P1 and P2 cost more than [#734](https://github.com/chrysaor/jaypay-rs/issues/734) accepts: weigh one process for the ledger and the sender.
- A bank offers no way to prove that a request can no longer be carried out: its unresolved payouts stay cases, and whether a merchant is paid another way is decided then.
- A counterexample that fits none of I1 to I10: decide what loss and delay is accepted and who handles it before the code changes.

## Links

- [#686](https://github.com/chrysaor/jaypay-rs/issues/686), [#727](https://github.com/chrysaor/jaypay-rs/issues/727)
- [#725](https://github.com/chrysaor/jaypay-rs/pull/725), [#726](https://github.com/chrysaor/jaypay-rs/pull/726)
- [The models](../../../models/settlement-gate/README.md)
- [Decision 0171](0171-a-reconciliation-of-the-ledger-names-the-scope-of-what-differs.md)
