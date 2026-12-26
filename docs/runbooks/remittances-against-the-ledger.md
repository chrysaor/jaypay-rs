# The check of the remittances against the ledger

`RemittancesDifferFromTheLedger` and `RemittancesNotCheckedAgainstTheLedger`. remittance-service compares each listed remittance with the entries its state asks for, entry by entry, and looks for the remittance of each entry of a remittance the journal got since the pass before, in passes that start every hour at a quarter past. At its end a pass reads a part of the remittances that are not listed again, and then a part of the journal, in a lap over both. It stops no remittance, changes no remittance and writes nothing to the ledger. The states and the rules are in [../flow-states.md](../flow-states.md#check-of-the-remittances-of-remittance-service-against-the-ledger), and what a `PASS` does not say is in [../limitations.md](../limitations.md#remittance-service).

Read it on the Remittance ledger check page of the admin console, which shows the passes with what each read and why one is not whole, how many remittances wait on the list, and the findings, or through the gateway:

- `GET /remittance/ledger-findings` lists the findings the alert counts, with `state=accepted`, `not-compared` or `all` the others, see [the contract](../api-contract.md#get-remittanceledger-findings).
- `GET /remittance/ledger-passes` lists the passes, the newest first, the size of the list in `listed`, and the lap each pass read in `lap`.

Do not change or delete a row of `remittance_ledger_pass`, `remittance_ledger_place`, `remittance_ledger_lap`, `remittance_ledger_finding`, `remittance_ledger_finding_action` or `remittance_ledger_to_compare`. A finding is cleared only by a step of a pass that judges the same remittance, or asks the ledger about the same id, and no longer finds it, up to an hour after what differed was mended. One that nothing can mend is [accepted](#accept-a-finding-nothing-can-mend).

## A remittance differs

`RemittancesDifferFromTheLedger` is critical: the wallet of a member or a clearing account holds money that the remittance does not account for, or lacks money it does.

1. Read `GET /remittance/ledger-findings`. `remittanceService` holds what the row of the remittance showed when the pass looked and `ledger` what the ledger kept under its id. `namedId` is the id of the remittance. A finding with a `lastAction` `ACCEPT` was accepted before and shows something else now: compare it with the values in `lastAction`.
2. `MISSING`: the state of the remittance asks for an entry, or for a bank claim, that the ledger does not keep. `UNEXPECTED`: the ledger keeps an entry the state forbids. `MISMATCH`: the entry is there and its key, an account, an owner, the amount, the currency, the direction or the number of its lines differs, or the bank claim is in another state. The [rules](../flow-states.md#rules-of-the-check-of-the-remittances-against-the-ledger) list what each state asks for.
3. Read the remittance on the Reviews page of the admin console when it waits for a person, and its entries in the journal of money-service by the keys the finding names. Find out which side is right before anything is changed.
4. Mend the side that is wrong by the way that already exists: an action on the review of the remittance, or an [adjustment of the ledger](../api-contract.md#post-ledgeradjustment-requests). The check page has no button that mends. Report the id of the remittance and the finding.
5. The alert stays until the next pass has judged the remittance again and no longer finds the difference, up to an hour later. A remittance with an open finding stays on the list, so every pass reads it.
6. `NOT_COMPARED` is no difference, and the alert does not count it. `remittanceService` says whether the remittance moved at both looks of the pass, the ledger did not answer for it, or its row cannot be read, such as a status this build does not know. With `passesSeen` of 2 or more, read the row of the remittance: a row no build can read keeps every pass `INCOMPLETE`.

## An entry has no remittance

`ENTRY_WITHOUT_A_REMITTANCE`: the journal holds an entry whose key names a remittance and remittance-service has no remittance with that id. `namedId` is the text the key names, which need not be a UUID, and the same UUID in capitals, in braces or without hyphens is another id.

1. Read `ledger` of the finding. It lists what the ledger kept under that id when a step last asked. While it starts with `entries walked`, it holds only the keys a page of the walk read: wait for the pass to leave `WALKING`, or for the next pass when this one has `entriesNotAsked` above 0.
2. Find out who posted the entry. Only remittance-service posts under these keys, so an entry without a remittance is a remittance that was lost, such as after a restore of the database `remittance`, or an entry somebody posted past the service.
3. A remittance that was lost is restored from a backup, and the finding is cleared and the remittance listed by the next pass. An entry that should not be there is reversed by an [adjustment of the ledger](../api-contract.md#post-ledgeradjustment-requests) and stays in the journal, so the finding stays too: [accept](#accept-a-finding-nothing-can-mend) it with the adjustment as evidence.
4. A finding whose `namedId` is longer than 225 characters cannot be asked about. It is never cleared and cannot be accepted, see [the limits](../limitations.md#remittance-service). Report it.

## Accept a finding nothing can mend

An operator accepts a finding whose cause is known and that stays as it is. It mends nothing, moves no money and changes no remittance and no entry. It says that a person looked at exactly these two values, and it takes the finding out of the alert until a step of a pass writes another value.

1. Do not accept a finding whose cause is not known, one with money that still has to be moved or booked, or one that the next pass may clear. After a restore of a database, find out what was lost instead of accepting what the pass finds.
2. Keep the evidence where others find it, such as the issue with the entries of the journal and the history of the remittance.
3. On the page, read both sides of the finding, give the reason and the evidence and press Accept, which sends the two values as the page shows them. Without the page, send `POST /remittance/ledger-findings/<findingId>/accept` with `reasonCode`, `reason`, `reference`, where the evidence is, and `remittanceService` and `ledger` exactly as the list showed them. 409 `FINDING_CHANGED` means that a pass saw another value meanwhile: read the finding again and judge it anew. The page reads it again itself and empties the reason, and accepts the new values only after a new reason and a new press. After a lost answer or a 503 the page sends nothing again: read the state and the history of the finding first. A repeat after a lost answer gets 409 `FINDING_ALREADY_ACCEPTED`, and `lastAction` names who accepted it. The same answer goes to the second of two staff members who accept at once.
4. 409 `FINDING_NOT_ACCEPTABLE` for an `ENTRY_WITHOUT_A_REMITTANCE` means that no step has asked the ledger for all the entries under its id yet, see [an entry has no remittance](#an-entry-has-no-remittance). For a `NOT_COMPARED` it means that there is no difference to accept.
5. 409 `FINDING_EVIDENCE_CUT` cannot be accepted: what the finding shows is cut, and a change behind the cut would not be seen.
6. An acceptance made by mistake is taken back with Withdraw on the page or `POST /remittance/ledger-findings/<findingId>/withdraw`, and the alert counts the finding again within a minute. `GET /remittance/ledger-findings/<findingId>/actions` keeps both.

An accepted finding counts again in the minute after a step wrote another value to it, also a value that differs only in a status, and `lastAction` then holds what was accepted beside what the finding shows. A finding that was cleared and comes back is a new finding nobody accepted.

## No pass ends whole

`RemittancesNotCheckedAgainstTheLedger`: for two hours no pass ended as `PASS` or `MISMATCH`, so nobody knows whether the two sides still agree. Read `GET /remittance/ledger-passes`.

1. A pass whose `result` is `INCOMPLETE` names what it could not show by the field that is set: `walked` false, the walk over the new entries did not reach the bound the ledger told; `entriesNotAsked` above 0, open entries without a remittance the ledger did not answer about; `notCompared` above 0, remittances it could not judge, see 6 of [a remittance differs](#a-remittance-differs); `ledgerWentBack`, see [the ledger went back](#the-ledger-went-back); `stopped`, a pause asked the pass to stop, and `stopAskedByChange` names it.
2. `INCOMPLETE` with none of these fields set and `entriesFrom` equal to `entriesUntil`: the bound the ledger told was the place the walk started from. The next pass asks again.
3. An open pass whose `asksFailed` is 8 and whose `movedAt` does not move waits for a ledger that does not answer and asks again every minute. The `WARN` of the worker `check-remittances-against-the-ledger` holds `why`. After 30 minutes without a step the pass ends `INCOMPLETE`. Bring money-service back. One of a release before 0.23.0 does not know the two questions, so upgrade money-service first.
4. No pass starts: read the Scheduled jobs page of the admin console, or [`GET /remittance/jobs/{name}`](../api-contract.md#get-remittancejobsname) for `check-remittances-against-the-ledger`. With `PAUSED` in `states` the check is paused until `paused.pausedUntil`, and `paused` names the staff member and the reason. An operator resumes it and asks for a pass, see [Pause, resume or run a check](scheduled-jobs.md).
5. No row at all, and no pause: read the log of the worker.
6. An open pass that moves has much to read. `remittancesRead` against the size of the list in `listed` tells how far it is.

## The ledger went back

A pass with `ledgerWentBack` got 409 `LEDGER_WENT_BACK` for a page of the walk, another `incarnation` than the place holds, or a lower `watermark` than before. After a refused page or another `incarnation` it gave its place up, found a new one at the bound the ledger told, compared the listed remittances and ended `INCOMPLETE`. The same step gave the lap up and began a new one.

1. Find out what the ledger lost: a restore of the database of money-service, or another ledger behind the same address. A ledger that was restored on purpose needs [a new incarnation](payout-control-incarnation.md).
2. The remittances that were listed are compared by the same pass. A remittance that agreed and rests had left the list, and the new lap reads it: each pass reads that lap after its own work until the pass is 55 minutes old, and what the restore lost of an old remittance becomes a `MISSING` when the lap comes to it. Do not rely on a `PASS` for the remittances from before the restore until [the lap](#the-lap-over-the-old-remittances) that began after it has ended.
3. A lower `watermark` alone gives up neither the place nor the lap, and neither does a restore while the place is empty, see [the limits](../limitations.md#remittance-service). When no lap with `afterTheLedgerWentBack` began after the pass, report it, and compare the old remittances by hand if the ledger did lose something.
4. After the remittances the new lap reads the journal. An entry from before the new place that names a remittance remittance-service does not have becomes an `ENTRY_WITHOUT_A_REMITTANCE` when the lap comes to it.

## The lap over the old remittances

The page says where the newest lap is under Old remittances read again, and `lap` of a pass in `GET /remittance/ledger-passes` tells the same. No alert reads it.

1. `lap.remittancesRead` grows from pass to pass while `lap.reads` is `REMITTANCES`, and `lap.entriesRead` once it is `ENTRIES`. A pass reads of the lap for 20 minutes after its own work, 200 remittances or 1,000 entries of the journal a step, and takes none once it is 55 minutes old.
2. `lap.heldBy` holds the answer of the ledger that kept the last step from moving the lap. The pass that wrote it ended, and the next pass reads from the same place. Bring money-service back. A `heldBy` that says `/ledger/remittance-entries` with the status 404 comes from a money-service older than this remittance-service: the lap waits at the end of its remittances, no lap ends and none begins, and the hourly passes go on. Deploy money-service.
3. A lap with `givenUpBy` ended because [the ledger went back](#the-ledger-went-back), and the lap after it has `afterTheLedgerWentBack`.
4. No pass has a `lap`: every pass is 55 minutes old before it has compared the list, or ends before, see [no pass ends whole](#no-pass-ends-whole).
5. A finding the lap opened is like any other: the remittance is on the list again, and the next pass compares it first. An `ENTRY_WITHOUT_A_REMITTANCE` the lap opened shows the keys the lap walked, `entries walked ...`, and is refused with `FINDING_NOT_ACCEPTABLE` until the next pass asked the ledger about that id and shows every entry of it. The lap changes no finding that is open already, so one that was accepted stays accepted when a later lap reads the same entry.

```sql
SELECT lap_id, started_at, moved_at, ended_at, after_the_ledger_went_back, remittances_read, remittances_read_to, remittances_until,
       entries_read, entries_read_to, entries_until, held_by, given_up_by
FROM remittance_ledger_lap ORDER BY lap_id DESC LIMIT 5;
```

## The list does not shrink

The page says how many remittances wait to be compared and since when the oldest was listed. A remittance leaves the list once a pass saw that it agrees with the ledger and rests. One that stays has not ended, keeps a finding, or has an open `ENTRY_WITHOUT_A_REMITTANCE` under its id. Nothing alerts on it.

```sql
SELECT listed.remittance_id, listed.listed_at, remittance.remittance_status
FROM remittance_ledger_to_compare listed LEFT JOIN remittance USING (remittance_id)
ORDER BY listed.listed_at LIMIT 50;
```
