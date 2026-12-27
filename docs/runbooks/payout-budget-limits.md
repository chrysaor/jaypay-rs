# Review a payout budget change

Use this procedure only in an isolated rehearsal with synthetic accounts. Keep every sender off and every operating limit at zero. A nonzero operating limit, enabling a sender and a bank connection each need separate owner approval. Migration 0084 creates no limits, users or access grants for operators.

## Before a request

1. Check that payout control is enforced, a [global staff stop](payout-stop.md) is open and no verification owns the decision. Under the stop the scheduled check starts no new verification, and one that already owns the decision is ended by its successor. Keep the stop in place. Record the control incarnation and revision. A restore or a mixture of rounds calls for reconciliation before another request.
2. Use two individually authenticated database logins in the money database. Verify who owns each login. Never use a shared pool login, a service, a migrator or an administrator as either person. The database distinguishes logins. It cannot detect a person holding two accounts.
3. For the rehearsal, the database administrator grants only connection and schema usage plus execution of `public.request_payout_limit(text,bigint,bigint[],bigint[],text,text)` to the requester. The reviewer needs connection and schema usage, read access to `public.payout_limit_request` and execution of `public.approve_payout_limit(text)`. Limit read access to authorized reviewers. Grant neither caller table writes or execution of the internal helper. Revoke temporary access after verification.
4. Use a new transaction at `READ COMMITTED` for each operation. Bind parameters through the database client. Keep reasons and references free of credentials, account details and customer data.

## Request and approve

The requester calls `public.request_payout_limit` with a unique request key, a positive merchant ID, the global KRW limits, that merchant's KRW limits, a reason and an evidence reference. Each array has four nonnegative integers, in order.

| Position | Measure |
| --- | --- |
| 1 | Payout count in the current verification round |
| 2 | Amount in won in that round |
| 3 | Unresolved payout count across rounds |
| 4 | Unresolved amount in won across rounds |

Use four zeros for each scope in a stopped rehearsal. A change to the first array affects every merchant. Missing limits prevent reservation. The database chooses the round. Only a verified publication advances it.

The reviewer reads the committed request by its exact key. Check the requester, reference, reason, merchant, both prior and proposed arrays, incarnation, control revision, round and budget version against the authorization. Leave an incorrect request unapplied. Use a fresh key for a correction. Only after checking the stored values may the other person call `public.approve_payout_limit` with that key. Save the committed receipt in the restricted change record.

Approval writes both limits and one receipt together. It leaves reservations, unresolved usage, holds and the stop intact. If usage exceeds a lower limit, the existing usage remains and a new reservation must fit both scopes. A pending request has no effect. Another approval changes the budget version and invalidates older proposals, even if the values return to the same amounts.

## Retry and rollback

After a timeout or a lost commit answer, roll back any failed transaction. Retry the same operation as the same login with exactly the original inputs. A committed replay returns the historical result. Ask the authorized database administrator to compare the latest receipt version with the current global and merchant limits and recorded usage. Neither operator needs direct access to those tables. For a stale version, obtain a new review. Do not change the key to bypass an unknown result.

Keep payouts stopped during rollback. The database administrator revokes temporary access, ends active operator sessions and reconciles committed receipts with the requests, limits and usage. Preserve both history tables and the migration. Use a new approved request to lower limits. Never delete a reservation or edit a round by hand. If the control incarnation changed, follow [control recovery](payout-control-incarnation.md) and keep the sender off.

See [the decision](../decisions/0244-two-logins-for-a-payout-limit.md) and [the reservation tests](../testing.md#models).
