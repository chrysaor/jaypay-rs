# 0259. A remittance is judged against the entries its state asks for and stays listed until both rest

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

Nothing compares a remittance with what the ledger keeps of it. The reconciliation of the ledger proves that the lines of an entry add up and that the balances follow the lines. It does not prove that a `COMPLETED` remittance has its credit, or that a refund went to the sender of that remittance. Two remittances whose debits name each other's sender leave every sum and every count as it was.

The checks of the top-ups and of the payments judge each row against its own entries. A remittance differs from both in three ways:

- Its entries are found by keys made from the id of the remittance, and three more hang on the key of the debit: `confirmed:`, `not-paid:` and `recovered:`.
- A final status is not always the end. A remittance that a person closed without the bank is refunded ahead of the bank, with a bank claim in the ledger. The row is `REFUNDED` while the claim still goes from `OPEN` to `SETTLED`, or to `RECOVERABLE` and `RECOVERED`.
- The row and the ledger are written at different moments by design. The ledger is always written first for a status, so no status is ahead of its entry. The flag `paid_after_refund` is the exception: it is set from the answer of the bank before the ledger is told.

This record covers the rules and the list of the remittances to compare. The pass that uses them, its routes and its alerts come later and have their own records.

## Options

For what a state asks for:

- Compare sums or counts per state. A swap between two remittances passes.
- One table from the state to the entries that must, may and must not be there, with the one shape each entry has. Chosen.

For a state the code cannot reach, such as a remittance to a member in `TRANSFERRING`:

- Judge it by the nearest rule. A row no step can write would pass or fail by accident.
- Say that it was not compared, with the reason. Chosen.

For the refund ahead of the bank, where the row and the claim move apart:

- Ask for the entries the row implies. A claim the ledger settled a moment before the row is marked would be a finding in every pass that looks at that moment.
- Ask for the entries the state of the claim implies, and compare the row with the claim only where the row says the ledger was told. Chosen.

For when such a remittance rests:

- When the claim is `SETTLED` or `RECOVERED` in the ledger. The row would leave the list while its own last write is still due, and nothing would look at it after that write.
- When the row says so: `bank_claim_answered_at` is set, and either the bank did not pay or a person acknowledged the payment. Chosen.

For which remittances a pass reads:

- All of them each pass. The cost grows with every remittance ever made.
- A list of those that still move, which the statement that stores a remittance writes. Chosen. It is the list of the top-ups of wallet-service again.

For the list and the remittance at a claim:

- Two statements in one transaction.
- One statement, with the remittance stored in a common table expression. Chosen: a test of the source can hold it to the one place that stores a remittance.

## Decision

- `domain/ledger_check` of remittance-service judges one remittance. It takes the row as read twice and what the ledger keeps of it, and answers put off, agrees and still moves, agrees and rests, or differs with a kind and the text of both sides. It uses no adapter and no framework.
- A row is first read into where the remittance stands: a type per kind of receiver, with only the states that kind reaches. A status or type that is not known, a membership id that is none and a state no step reaches make the row unreadable, which is `NOT_COMPARED`.
- The table of [the flow states](../flow-states.md#rules-of-the-check-of-the-remittances-against-the-ledger) says what each state asks for. An entry that must be there and is not is `MISSING`. One that is not named is `UNEXPECTED`, also while the remittance still moves. One that is there with another key, account, owner, amount, direction, currency or number of lines, or twice, is a `MISMATCH`. With several differences the kind is the first of `MISSING`, `UNEXPECTED` and `MISMATCH`, and the text names them all.
- `REFUND_CLOSED` asks for the debit unless the ledger refused the refund with `NO_DECREASE` or `DECREASE_NOT_APPLIED`. It asks for no refund of any request and no bank claim, also when the remittance was closed without the bank before: the ledger opens a claim only when it takes the refund.
- `COMPLETED` to a bank account asks for the confirmation, and `REFUND_CLOSED` forbids it. No reason of a refusal depends on it.
- For a refund ahead of the bank the entries follow the state of the bank claim. The row contradicts the claim, a `MISMATCH`, when `bank_claim_answered_at` is set and the claim does not fit `paid_after_refund`, or when a person acknowledged the payment and the claim is not `RECOVERED`. The remittance rests when `bank_claim_answered_at` is set and either `paid_after_refund` is false or the acknowledgement is recorded.
- A `REFUNDED` remittance with `refunded_by_request_id` asks for the refund of that request, which the ledger must tell as a refund of this debit, and for no claim.
- Migration `0010` adds `remittance_ledger_to_compare` with the id of the remittance and the time it was listed, without a foreign key, and lists the remittances that do not rest by the rule above. A test stores every combination of the columns the rule reads and compares the list with the rule in the domain.
- `claim` stores the remittance and lists it in one statement. A repeat of a request id stores nothing and lists nothing. A test of the source finds one statement that stores a remittance and the listing in it.
- 0.22.0 neither reads nor writes the table. A remittance that an instance of 0.22.0 stores during a mixed deployment is not listed. The pass has to find it by the entries of the ledger.

## What we gave up

The rules read `refund_refusal` as it was last written. A remittance that was closed with another reason than the first refusal is judged by the last.

A finding is the right answer for some paths the code can reach today: a confirmation that money-service answers without posting, a refund of the usual shape that raced with a closing without the bank, and a claim confirmed by one person while the bank answers another that it did not pay. The rules show them and mend nothing.

A remittance that rests is not read again by the rules of this record. An entry changed after that is found only by a later lap over the resting remittances.

The evidence of a finding is text, cut at 2,000 characters for the remittance and 4,000 for the ledger. It is for a person and not for a program.

The first fill reads the whole table once, and the size of the table in production was not measured.

## When to decide again

When a remittance gets a fee or a third line, when a state is added, when the ledger gives a refund in parts to a remittance, or when the row of a remittance is written before its entry.

## Links

- [#899](https://github.com/chrysaor/jaypay-rs/issues/899)
- [0208](archive/0.22.0/0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md), the two reads this follows
- [The rules in the flow states](../flow-states.md#rules-of-the-check-of-the-remittances-against-the-ledger)
