# 0220. The list of the bank is kept apart, and an answer that contradicts it replaces nothing

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

[0201](0201-cash-matching-checks-the-expected-bank-statements.md) lets money-service match cash only against the statements the bank is expected to have issued, and leaves open where that inventory comes from. [#687](https://github.com/chrysaor/jaypay-rs/issues/687) adds it. The highest revision among the received statements cannot be the inventory, because a statement that never arrived is not among them.

The bank then says the same thing twice, in its list and in its statement, and the two can contradict each other or what the bank said before. The review of the first version found that such a state was stored nowhere: the bank was asked again each minute, a day with an older statement used up its daily check, and nobody could read what had differed.

## Options

1. Derive the expected statements from the ones that were received.
2. Keep the list of the bank apart, and let the last answer replace what was kept.
3. Keep the list of the bank apart, replace nothing by an answer that contradicts what is kept, and record the contradiction.

## Decision

Option 3.

- `bank_statement_issue` keeps what the bank listed, from another call than the statement. A listed document that is not in force shows a missing or corrected day.
- The number the bank gives each issue of a day decides which is newer. The time an answer arrived does not.
- One document and one number have one content. An answer that breaks this is not a correction.
- An answer that contradicts what is kept does not take its place. It is one row of `bank_statement_disagreement` for the day and the side that said it, with what was said and what is held. The same side closes it with an answer that agrees or is newer. When it contradicts in another way, the open row ends as `SAID_OTHERWISE` and a new one opens, so what it said before stays readable.
- The list supports the comparison of the balances and does not decide it. The first statement of a day is kept and reconciled as before also when the list contradicts it, and the contradiction is recorded beside it. An answer that is what the bank listed then takes its place as the next revision, also under the same number.
- The bank is asked about such a day again a minute after the first time, then after a wait that grows with how long it has disagreed, up to an hour. A statement its list names and that is not in force, by its number or its content, is asked for on the next check, a minute later at most, however old the day is. When the bank then gives none, it is asked again a minute after the first try, then after a wait that grows up to an hour. The same wait holds for a list the bank does not give. A disagreement counts no recheck.
- An answer that would take the place of a kept one is discarded when the bank was asked for it before another instance stored a newer answer. It is no disagreement, and the bank is asked again.
- A page of the lines is asked for by the revision of banking-service and not by the document, because the content in force can change under the same document.
- `GET /banking/statement-reconciliation/issues` names such a day in `disagreements` and leaves it out of `issues`, and so the day whose document the answer used.
- A new document with the same content is kept as the next revision, and the day is not judged again. Its differences would otherwise be closed as corrected by the bank although nothing was corrected.

Option 1 cannot see a missing statement. Option 2 loses the evidence that the bank changed its word, and an older answer could take the place of a newer one.

## What we gave up

- A bank that takes back a correction and means it has to issue the day again under a new number. Until then the day stays open.
- While a day disagrees, the comparison of the balances goes on with the statement that is kept. That can be a first statement the list contradicts, or a kept one whose later answer has a lower number or another content under the same number. If the bank meant that answer, the comparison uses a wrong balance until the bank issues the day under a new number. Only the disagreement and its alert show it.
- An operator cannot close a disagreement.

## When to decide again

When a real bank is connected whose statements carry no number that grows with each issue, or that corrects a statement under the same document.

## Links

- [#687](https://github.com/chrysaor/jaypay-rs/issues/687)
- [0200](0200-cash-reconciliation-allocates-each-movement-once.md), [0201](0201-cash-matching-checks-the-expected-bank-statements.md)
