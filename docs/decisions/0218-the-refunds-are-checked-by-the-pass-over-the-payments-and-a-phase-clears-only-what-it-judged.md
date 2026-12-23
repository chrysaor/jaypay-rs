# 0218. The refunds are checked by the pass over the payments, and a phase clears only what it judged

## Release

0.22.0 (unreleased)

## Status

proposed

## Context

The [check of the payments](0215-the-check-of-the-payments-reads-what-is-new-and-a-pass-speaks-only-for-what-it-read.md) compares each payment with its debit and says nothing about the refunds of it. The reconciliation of a merchant compares the totals of its refunds, so it does not see a refund that reached another payer, two errors that cancel each other, or a refund that staff closed although the ledger holds its entry. That last one can pay the payer twice, because closing gives the amount back to what is refundable. [#688](https://github.com/chrysaor/jaypay-rs/issues/688) asks for the comparison refund by refund.

## Options

1. A pass, a lease, a place in the journal and tables of its own for the refunds.
2. Three more phases at the end of the pass over the payments, with a range of refunds beside the range of payments in the same row.
3. Only the walk of the journal, without asking about each refund.

For a refund that an old release recorded without a command: an exception by its age, or none.

## Decision

Option 2, and no exception.

- **One pass.** The entries of refunds are in the same journal as those of the debits. Two places in one journal can disagree after a restore, and an operator would read two tables about one payment.
- **What is asked.** `POST /ledger/refund-records` for up to 200 refunds at once. A refund is judged only when it was the same before and after the question. The number of its attempts at the ledger is part of that, because a refund can go from `NO_WALLET_TO_RECEIVE` to `REQUESTED` and back.
- **No answer is never "nothing".** `REFUND_WITHOUT_AN_ENTRY` needs the ledger to say `NOTHING`. When it does not answer about a refund that nobody has either, it does not know the question or is down, and the pass waits for it as it does for payments and marks no refund.
- **A phase clears only what it judged.** A finding of a refund holds the payment and the refund, and the phases of the payments neither read nor clear it. `REFUNDS_OVER_THE_PAYMENT` names the payment alone and belongs to the phases of the refunds. Without this rule each pass would clear and find the same difference again, and end its acceptance.
- **A refund can have two findings.** An entry of a refund that was not made is reported also when its content differs, so the graver one is not hidden.
- **The walk hands over, the refunds judge.** The walk of the journal writes no finding for an entry whose key names a refund. It hands the refund to the phase that looks back at refunds, so one entry has one finding, one evidence and one acceptance. An entry of a refund whose key names none is a finding of the walk.
- **A refund is its number together with its payment.** A restored database can give the number to another payment.
- **An older ledger does not answer.** One whose journal does not list the entries of refunds makes the pass wait and end `INCOMPLETE`. The passes from before this rule become `INCOMPLETE` too, and the next one reads the journal from its start.
- **Nothing is stopped or mended.** The findings that can cost money raise `RefundDiffersFromTheLedger`, which is critical.

## What we gave up

A pass takes longer, and a ledger that answers about payments and not about refunds keeps it from ending whole. Every refund from before 0.18.0, which has no command, is a `REFUND_EVIDENCE_BROKEN` although nothing is wrong with the money. These phases do not look for an entry in the journal that no refund has: the walk of the journal brings it to them.

## When to decide again

When the payouts are checked one by one too and the pass can no longer end within its hour.

## Links

- [#688](https://github.com/chrysaor/jaypay-rs/issues/688)
- [0212](0212-a-finding-is-accepted-as-it-is-shown-and-counts-again-once-it-shows-something-else.md), how a finding is accepted
- [0215](0215-the-check-of-the-payments-reads-what-is-new-and-a-pass-speaks-only-for-what-it-read.md), what a pass reads and says
