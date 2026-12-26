# 0263. A finding of a remittance is accepted as it is shown, and an entry alone only after the ledger was asked

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The check of the remittances against the ledger keeps its findings, [0262](0262-a-pass-over-the-remittances-walks-the-new-entries-compares-the-listed-remittances-and-looks-again-at-those-that-moved.md), and until now nobody could read them without the database, and nothing alerted on them. Some findings stay for good: an entry that was posted past the service and reversed by an adjustment stays in the journal, and so does its finding. An alert that such a finding keeps raised hides the next one.

The checks of the top-ups and of the payments have the answer, decision [0212](archive/0.22.0/0212-a-finding-is-accepted-as-it-is-shown-and-counts-again-once-it-shows-something-else.md): a person accepts exactly the two values a finding shows, and the finding counts again once it shows another value.

Two facts of the remittances differ from the top-ups:

- The finding of an entry without a remittance is written twice. A page of the walk writes the keys it read, and the step that asks the ledger about the id writes everything the ledger keeps under it. wallet-service tells the two apart by a column and by the pass that walked the whole journal. The pass of the remittances walks only the new entries, so no pass walks the whole journal.
- An id longer than 225 characters cannot be asked about, so its finding holds what the walk read for good.

## Options

For what is accepted:

- The finding, whatever it shows later. A finding that got worse would stay silent.
- The two values the request names, which must be the ones the finding shows, as the other two checks do.

For an entry without a remittance that only the walk has seen:

- Accept it as it is shown. The walk may have read one entry of three, and a person would accept a part.
- Add a column that says whether a step asked, as wallet-service has. That is a migration for a fact the value already tells.
- Refuse it while `ledger` holds what a page of the walk wrote, which the rules write with a fixed beginning.

For the routes that pause the check and ask for a run:

- Build them here, in the shape wallet-service had before #1038.
- Wait for the shape the checks of the top-ups and of the payments get in [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038).

## Decision

Five routes behind the gateway, in the shape of wallet-service: `GET /remittance/ledger-passes`, `GET /remittance/ledger-findings`, `GET /remittance/ledger-findings/{findingId}/actions` for every staff role, and `POST /remittance/ledger-findings/{findingId}/accept` and `.../withdraw` for an operator or an admin. The service refuses an action without the name of a staff member, and names staff only to the admin console.

An acceptance names `remittanceService` and `ledger` as the list showed them, a reason code, a reason and a reference to the evidence. The statement locks the row of the finding, reads it again and appends one row to `remittance_ledger_finding_action`, which migration `0011` already has. It refuses a cleared finding, a `NOT_COMPARED`, a value that reached its longest length, a finding that shows something else than was sent, and a finding that is accepted as it is. Two staff members who accept at once keep one acceptance. It changes no remittance, no entry, no finding and no pass.

A finding is accepted while its newest action is an `ACCEPT` with the two values it shows now. The routes and the gauges read that from one statement. A step of a pass that writes another value opens it again, and a finding that was cleared and comes back is a new row nobody accepted.

An `ENTRY_WITHOUT_A_REMITTANCE` is accepted only while `ledger` holds what a step that asked the ledger wrote. The rules write what a page of the walk read with the beginning `entries walked`, and tell by that beginning. So an id longer than 225 characters is never accepted. A page of the walk that reads a new entry under an id with a finding writes its keys in the place of an answer of the ledger, or behind the keys other pages read. So an accepted finding is open again as soon as an entry joins it, also while the ledger does not answer about the id, and is accepted again only after the next answer.

The Remittance ledger check page of the admin console is the page of the other two checks with the kinds and the counts of the remittances: the passes, how many remittances wait on the list and since when the oldest does, the open findings, the accepted ones and the remittances not compared, with the history of each. It has no button that mends.

Two alerts, as the other two checks have: `RemittancesDifferFromTheLedger`, critical, while a finding is open and not accepted as it is now, and `RemittancesNotCheckedAgainstTheLedger`, warning, when no pass ended `PASS` or `MISMATCH` for two hours.

The routes that pause the check, lift a pause and ask for a run wait for #1038.

## What we gave up

The actions on a finding are a third copy of the same statements. Sharing them is a change of its own.

A finding of an id longer than 225 characters keeps `RemittancesDifferFromTheLedger` raised until the entry is mended, because nobody can accept it.

Whether a step asked about an entry is told by the beginning of a text the rules write, and not by a column. A build that changed that beginning would have to change the rule with it, and one test holds the two together.

Until #1038 reaches remittance-service, a pause is a row no route writes.

The size of the list is shown and not measured: no gauge and no alert tells that a remittance stays listed.

## When to decide again

When the actions on a finding are shared between the three services. When the lap over the old remittances writes findings for remittances that are not on the list. When the three checks get one alert between them, [#939](https://github.com/chrysaor/jaypay-rs/issues/939).

## Links

- [#899](https://github.com/chrysaor/jaypay-rs/issues/899)
- [0262](0262-a-pass-over-the-remittances-walks-the-new-entries-compares-the-listed-remittances-and-looks-again-at-those-that-moved.md), [0212](archive/0.22.0/0212-a-finding-is-accepted-as-it-is-shown-and-counts-again-once-it-shows-something-else.md)
- [States](../flow-states.md#check-of-the-remittances-of-remittance-service-against-the-ledger), [runbook](../runbooks/remittances-against-the-ledger.md)
