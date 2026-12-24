# A new start of the matching of the bank statements

money-service pins the statements of the bank each minute and matches their lines with the ledger, see [flow states](../flow-states.md#statements-of-the-bank-pinned-for-the-matching). Two reasons stop it until a person acts: `FINAL_DAY_CORRECTED` and `START_NOT_THE_LEDGER`. Nothing on this page stops a payment, a payout or the daily comparison of the balance of the bank, which still decides about each day. Decision [0223](../decisions/0223-a-correction-of-a-final-day-is-verified-again-or-taken-by-a-person-who-sets-a-new-start.md).

No page of the admin console shows this yet. Both requests are in [the API contract](../api-contract.md#get-ledgercash-reconciliationstart).

## Read where it is stopped

1. Sign in as a staff member the way the admin console does, and keep the token in a file only you can read: `python3 scripts/stack/sign_in.py <admin> staff jaypay-admin-console <you>`, which reads the password from its input. `<admin>` is the admin listener of the gateway. Delete the file when you are done.
2. `GET <admin>/api/money/ledger/cash-reconciliation/start` with the token. Any staff role may read it.
3. `incomplete.reason` says why the statements are not verified, `incomplete.day` at which day and `incomplete.since` since when. `generation` is the start in force, and `starts` lists every start with who set it and why.
4. Any other reason than the two above needs no new start. See the table of [flow states](../flow-states.md#statements-of-the-bank-pinned-for-the-matching). `START_STILL_WATCHED` ends on its own, about six days after the first compared day.

## `FINAL_DAY_CORRECTED`

The bank issued a day again that money-service took as final: the day of the start, or a day before the watched days after later days were pinned.

1. Compare `stopped.kept`, the statement money-service keeps for `incomplete.day`, with `stopped.listed`, the one the bank lists now. `stopped.listed` is null when banking-service did not answer: read again.
2. Find out from the bank why it corrected the day, and keep where that is recorded. This is the evidence the request names in `reference`.
3. `stopped.newStartDay` is the day the new start will be of: the day before the corrected one, or the corrected day itself when it is the first start, which has no day kept before it. You do not choose it. When it is null, the next look goes on without a person, because it verifies the day again or because a new start was set a moment ago: wait a minute and read again.
4. An `admin` sends `POST <admin>/api/money/ledger/cash-reconciliation/start` with a new UUID as `requestId`, `generation`, `stoppedFor` `FINAL_DAY_CORRECTED`, `day` from `incomplete.day`, `listedDocument` from `stopped.listed.document`, `reasonCode`, `reason` and `reference`.
5. Read the state again after a minute. The pass verifies the corrected day and the later ones from the new start. The days after the corrected one are `CHAIN_NOT_VERIFIED` until the bank issues them again with the new balances. When it never does, nothing here helps, see [limitations](../limitations.md).

## `START_NOT_THE_LEDGER`

A recount of the day the start was counted on found another balance of the `BANK` account than the start keeps.

1. Compare `stopped.kept` with `stopped.accepted`. Find why the day was recounted in [the runbook of the checkpoint](bank-balance-checkpoint.md): a finding that was accepted, or a repair.
2. `stopped.sameBoundary` false means the recount went up to another place of the ledger. No new start takes that, the request answers 409 `START_BOUNDARY_MOVED`, and the pass stays stopped until a release that does, see [limitations](../limitations.md).
3. An `admin` sends `POST <admin>/api/money/ledger/cash-reconciliation/start` with a new UUID as `requestId`, `generation`, `stoppedFor` `START_NOT_THE_LEDGER`, `day` from `incomplete.day`, no `listedDocument`, `reasonCode`, `reason` and `reference`.
4. The new start keeps the statement of the old one and the recounted balance. The next look goes on.

## What the answers mean

- 201 is the new start. A lost answer is taken by sending the same request again, which answers 200 with the same start.
- 409 `START_CHANGED`: another person set a start meanwhile, or the bank issued the day once more since you read it. Read again and compare again.
- 409 `PASS_NOT_STOPPED_THERE`: the pass is not stopped at that day for that reason any more. Read again.
- 409 `REQUEST_ID_REUSED`: the `requestId` set another start. Use a new one.
- 503 `STATEMENTS_NOT_LISTED`: banking-service did not answer. Send the same request again.
- 503 `RECORD_BUSY`: the pass was writing and held its row for longer than a second. Nothing changed. Send the same request again.
- 403 `CASH_START_NOT_GRANTED`: the step needs `admin`.

A new start changes no pin, no item and no match. What was matched stays matched, and the walk of the ledger keeps its place.
