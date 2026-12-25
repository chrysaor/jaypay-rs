# 0250. The pass over the payments judges their payouts, and a payout that started waits in a list

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The pass of payment-service compared each payment with its debit and each refund with its entry, and nothing compared a payout. A payment that was `SETTLED` without a confirmation in the ledger, a payout the ledger recorded for another merchant or amount, and an entry of a payout that payment-service never made were seen only by the totals of a merchant, which agree when two payouts are exchanged. Since [#899](https://github.com/chrysaor/jaypay-rs/issues/899) `POST /ledger/payment-records` tells the payout of each payment.

A payment is read by one pass, between one and two hours after its request, and its payout comes later. A payout also takes several steps on both sides, and either side may be a step ahead of the other. A finding for a payout that only goes its way would be the worst result: a person would stop reading the list.

## Options

For what a difference is:

- Compare every field at every look. The fee of the payout and the answer of the bank move while the payout runs, so this finds payouts that are fine.
- Compare only when the payment is `SETTLED`. A payout the ledger keeps for a payment that started none is then never seen.
- Sort every pair of what payment-service keeps and what the ledger tells into agreement, under way or one of three kinds, in a function of the domain, and take under way whatever is not in the table.

For which payments a pass reads again:

- Put them into `payment_ledger_late_debit`, which the pass already reads. An instance of 0.22.0 takes a payment out of it as soon as it judged the debit, so during the rollout the payout would be dropped unseen.
- Keep a finding row open for them. 0.22.0 clears every row of a payment it judged, and a row that is no finding would count in the lists.
- A table of its own that 0.22.0 does not know.

For the records of the ledger that contradict each other, `LEDGER_EVIDENCE_BROKEN` already exists. A finding is unique by payment and kind, so the broken evidence of a debit and of a payout of one payment would share a row and overwrite each other, and the rule that only a step that judged the payout clears a payout row could not tell them apart.

## Decision

- `payout_check::judge` takes the payment as read before and after the question and what the ledger told, and answers not judged, under way, agrees or one of `PAYOUT_WITHOUT_AN_ENTRY`, `ENTRY_OF_A_PAYOUT_NOT_MADE` and `PAYOUT_DIFFERS`. A payout the ledger answers as `DISAGREES` is a `PAYOUT_DIFFERS` whose `ledger` starts with `DISAGREES`.
- The payout is read in the statement that reads the payment: whether it started, whether it is recorded, what was owed and kept back, whether an attempt moved money, and the numbers of a prepared movement and its return. The two looks of a step compare it too, so a payout that moves during the question is not judged.
- It compares the merchant, what was owed and what was kept back. What was sent is their difference. The fee is not compared, the debit fixed it.
- A confirmation is required once the payment is `SETTLED` with something sent or a prepared movement has its number, and forbidden when nothing was sent. A started payout that is not recorded, a recorded one that waits for the bank, and a return the ledger tells first are under way.
- The text of a finding holds only what was compared, so it does not change while nothing changes, and an acceptance stays.
- An answer without the field `payout` is one of a money-service before 0.23.0: no payout is judged, and no row of a payout is cleared. `null` says that the ledger keeps none.
- `payment_ledger_late_payout` holds a payment from the transaction that starts its payout until a step saw the payout agree with nothing more to come. A payment whose payout can still start stays in it, because the payout could start between the read of a step and its write, and the step would take out the row that was just put in. The migration puts in the payments that are `PAID` with a payout started, and a step puts in each payment whose payout it found to differ, so that an instance of 0.22.0 that clears the row of a kind it does not know during the rollout does not end the finding. The phase that looks back reads them.
- The payout and the debit of a payment are judged apart and can both be findings. The payment counts once in the pass.
- No new alert: the kinds count under `PaymentsDifferFromTheLedger`.

## What we gave up

After a payout agreed, nothing reads it again unless the debit of the payment is walked or it has an open finding. A second transfer of the bank, a recovery, a return or a changed entry after that, a payout that 0.22.0 started during the rollout, and an entry of a payout for a payment that never started one stay unseen until the pass over all payments of [#899](https://github.com/chrysaor/jaypay-rs/issues/899). Handing the entries of a payout over from the walk of the journal would close most of it, and needs a new field of `GET /ledger/payment-entries` and a change of what the walk counts.

A payout that stays under way for good, such as one the ledger returned and payment-service never recorded, is read by every pass and is no finding. The alerts of the settlement tell it.

A payout that breaks the contract makes the whole answer no answer, so the debits of that question are not compared either.

## When to decide again

When the pass over all payments exists, when a state that was taken as under way turns out to hide a loss, or when the list grows with payouts that never end.

## Links

- [#899](https://github.com/chrysaor/jaypay-rs/issues/899)
- [0218](archive/0.22.0/0218-the-refunds-are-checked-by-the-pass-over-the-payments-and-a-phase-clears-only-what-it-judged.md), a phase clears only what it judged
- [States](../flow-states.md#check-of-the-payments-against-the-ledger)
- [Runbook](../runbooks/payments-against-the-ledger.md#a-payout-differs)
