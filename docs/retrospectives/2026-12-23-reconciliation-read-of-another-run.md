# A ledger check could finish with the read of another run

## What happened

While testing [#732](https://github.com/chrysaor/jaypay-rs/issues/732), two checks read the same control revision. The store accepted the ordinary check's read when finishing the check that owned the payout hold. The test called the store directly. The scheduler does not start deciding checks.

## Cause

The read carried the snapshot time and control revision. Neither identified the run that took the snapshot. The store used the run ID from the caller's claim when it recorded the result.

## Fix

The store attaches the claim's run ID to the read and checks it before writing any findings or completing the run. The owner can still finish with its own read after a refusal.

## Why the checks missed it

The previous tests rejected publication by a different run. They passed each read to its own claim, so they never exchanged reads before publication.

## What changed so it is caught next time

The [database tests](../../backend/services/money-service/tests/payout_obligations/verification.rs) exchange reads at the same revision and check that the owner can still finish. The [model](../models/settlement-gate/FreshVerification.tla) includes a weaker rule that accepts another reader.
