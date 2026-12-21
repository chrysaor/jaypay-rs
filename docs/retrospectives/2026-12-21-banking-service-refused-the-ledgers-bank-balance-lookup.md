# Banking-service refused the ledger's bank balance lookup

## What happened

A test sent a bank balance lookup with a verified money-service identity. Banking-service returned 403 `CALLER_NOT_ALLOWED`. The failure was reproduced during work on [#687](https://github.com/chrysaor/jaypay-rs/issues/687).

## Cause

The [API contract](../api-contract.md#get-bankingstatement-reconciliationbalance) names money-service as the caller. The network policy allowed the connection, but the service identity guard had no route entry for that lookup.

## Fix

Allow money-service to call `GET /banking/statement-reconciliation/balance` with its verified identity.

## Why the checks missed it

The network policy check compared pairs of workloads. The bank statement tests exercised the handler without the service identity guard, so they did not verify permission for the route.

## What changed so it is caught next time

The service identity test sends the balance lookup with a query parameter and verifies that money-service is admitted. It also checks that payment-service is refused and that money-service cannot read staff-only statement revisions.

## What an operator does with a cluster that ran the code

During a rolling update, requests routed to older banking-service instances can still receive 403. Check the banking-service logs for `CALLER_NOT_ALLOWED` on this path and confirm that the latest comparison advances through the reconciled days. A refusal before a pending day exists can leave no comparison row. Check for continued `BANKING_DID_NOT_ANSWER` outcomes and days waiting for comparison after the update. Review differences the resumed comparison closes as later bank days are processed.
