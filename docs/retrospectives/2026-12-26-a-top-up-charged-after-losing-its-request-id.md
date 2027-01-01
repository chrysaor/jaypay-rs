# A top-up could charge after losing its request id

## What happened

An earlier wallet-service could see a request id available, then charge the bank after a different balance change had taken that id. The ledger would refuse the wallet credit. This sequence describes a reachable outcome in the earlier design. It does not report a production occurrence.

## Cause

The earlier request id check read the ledger. It did not claim the request id or prevent another flow from taking it before the wallet's asynchronous bank call.

## Fix

Commit a claim before the wallet schedules the bank call. Process the claim reply and store the charge command in one saga transition. Continue using the existing deadlines and bank recovery.

## Why the checks missed it

The earlier admission check covered ids already in use. It did not cover a second transaction claiming an id after the admission read.

## What changed so it is caught next time

Model both orders of the competing requests, delayed replies and old workers in the [decision](../decisions/archive/0.23.0/0250-claim-a-top-up-before-charging-the-bank.md). Verify the ledger rejects a competing balance change once a top-up claims the id.
