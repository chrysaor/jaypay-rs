# Review a payout budget change

Use this procedure only in an isolated rehearsal with synthetic accounts. Keep every sender off and every operating limit at zero. A nonzero operating limit, enabling a sender and a bank connection each need separate owner approval. Migrations 0084 and 0090 create no limits, users or access grants for operators. The steps are written for the limits of payouts that are sent one by one. [The limits of a batch](#the-limits-of-a-batch) says what differs for a transfer for many payments.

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

## The limits of a batch

A batch has its own limits, its own functions and its own history: `public.request_payout_batch_limit(text,text,bigint,bigint[],text,text)`, `public.approve_payout_batch_limit(text)`, `public.payout_batch_limit_request` and `public.payout_batch_limit_receipt`. The stop, the two logins, the stale request, the retry and the rollback are those of this page. The request takes a key, a scope, a merchant ID, the amounts in won, a reason and an evidence reference, and changes one scope.

| Scope | Merchant ID | Amounts |
| --- | --- | --- |
| `TOTAL` | null | The amount of all batches in a verification round, then the unresolved amount across rounds |
| `DEFAULT` | null | The largest batch of a merchant without a value of its own |
| `MERCHANT` | the merchant | The largest batch of this merchant. It replaces the default, also when it is smaller |

- A limit nobody approved is zero, and no figure above zero is approved yet.
- Both total amounts must be at least as large as the largest batch of every scope, or the request and the approval are refused, because such a batch could never leave. Raise the total first, and lower it last.
- The largest batch of a merchant, `DEFAULT` or `MERCHANT`, cannot be above 100,000,000,000 won, what banking-service sends in one transfer. The request is refused. This is a technical bound and no approved limit, and the total limits have none.
- No limit of a batch goes above zero while a limit of payouts that are sent one by one is, or while one of those payouts is unresolved. Lower those limits to zero first. Once a total limit of batches exists, at zero too, no payout gets a first grant alone.
- A lower limit leaves an open batch with its grant. A batch without one is refused until it fits.
- `payout_batch_wait` lists each merchant without a batch, with the reason, the start and the amount. A larger limit makes no batch by itself: the next request of the day does. `DRAFT_STOPPED` does not end with a limit, see [the check of a stopped batch](scheduled-jobs.md#check-a-stopped-batch-again). A batch is never split, so `OVER_THE_MAXIMUM` ends only with a larger limit, and the amount grows with each day. `TOO_MANY_PAYMENTS` says that more than 10,000 payments are ready. No limit and no action ends it yet, and the number grows with each sale. `HELD_BY_EVIDENCE` does not end with a limit, see [held batches](payout-sender-cutover.md#held-batches).
- The end of a batch frees its unresolved amount and keeps its amount of the round. A hold counts it as unresolved again, also above the limit, and other merchants then wait for the room.

## Retry and rollback

After a timeout or a lost commit answer, roll back any failed transaction. Retry the same operation as the same login with exactly the original inputs. A committed replay returns the historical result. Ask the authorized database administrator to compare the latest receipt version with the current global and merchant limits and recorded usage. Neither operator needs direct access to those tables. For a stale version, obtain a new review. Do not change the key to bypass an unknown result.

Keep payouts stopped during rollback. The database administrator revokes temporary access, ends active operator sessions and reconciles committed receipts with the requests, limits and usage. Preserve both history tables and the migration. Use a new approved request to lower limits. Never delete a reservation or edit a round by hand. If the control incarnation changed, follow [control recovery](payout-control-incarnation.md) and keep the sender off.

See [the two logins](../decisions/0244-two-logins-for-a-payout-limit.md), [the limits of a batch](../decisions/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) and [the reservation tests](../testing.md#models).
