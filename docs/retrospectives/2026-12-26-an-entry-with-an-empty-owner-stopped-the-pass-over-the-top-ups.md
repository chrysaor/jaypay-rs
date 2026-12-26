# An entry with an empty owner could stop the pass over the top-ups

## What happened

The walk of the journal answers an entry through a `RECHARGE_SUSPENSE` account whose owner is empty with the `requestId` `""`. wallet-service has no top-up under that id and kept the entry as an `ENTRY_WITHOUT_A_TOP_UP`. The table `top_up_ledger_finding` allowed a `request_id` of 1 to 255 letters, so the insert failed, the step wrote nothing, and every turn failed again at the same page. No pass ended. It was found by reading the code for [#899](https://github.com/chrysaor/jaypay-rs/issues/899), and no environment is known to hold such an entry. 0.22.0 has the fault.

## Cause

The constraint was written for the id of a request. The finding of an entry is named by what the entry names, which is the owner of an account or the key of the entry, and money-service does not refuse an empty owner.

## Fix

Migration 0015 of wallet-service lets `request_id` of a finding be empty, up to 255 letters, and 0016 checks the rows there were, so that no scan of the findings holds back a pass or a person. 0.22.0 runs on that schema and no longer fails there.

## Why the checks missed it

The tests of the pass posted entries only under ids of requests and under keys of entries. No test gave the pass what the contract of the walk allows and a top-up never produces.

## What changed so it is caught next time

`an_entry_of_a_top_up_under_an_empty_id_is_a_finding_and_stops_no_pass` in `tests/ledger_pass.rs` of wallet-service posts such an entry, and failed with the error of the constraint before the migration. `ledger_questions.rs` reads an answer with an empty id among the ids asked. `docs/flow-states.md` says that the `request_id` of a finding may be empty or no id of a request.
