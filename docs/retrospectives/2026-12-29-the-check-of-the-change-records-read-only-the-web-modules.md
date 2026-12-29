# The check of the change records read only the web modules

## What happened

The pull request that lets an operator ask the bank to cancel a payout failed its check: the new route had a row in `docs/change-records.md` but, the check said, no route. The route was there. Four routes on `main` had no row and nothing had said so: `prepare` and `inquire` of the payout batches in banking-service, and `accept` and `withdraw` of a finding in remittance-service.

## Cause

`change_records.py` read `adapter/web.rs` and the files under `adapter/web/`. These routes are registered in other files of `adapter`.

## Fix

The check reads every file under `adapter`, and the four routes have their rows. Each of them already kept its record, so no code of a service changed.

## Why the checks missed it

The check stayed silent about a file it did not read. Its tests put each route in a web module.

## What changed so it is caught next time

A test registers a route in another file of `adapter` and expects the check to ask for its row. The routes that `jaypay-common` registers for a service are still not seen.
