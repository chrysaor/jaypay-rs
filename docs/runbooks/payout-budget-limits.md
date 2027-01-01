# Change the limits of the payouts

A merchant is paid by batch, and no batch is granted without a total limit and a largest batch above zero. Both start at zero, on a new database and after an upgrade from 0.22.0. Two people change them in the database money, and only under a stop of every payout. Every amount above zero needs the approval of the owner in each environment, before the request. One person changes the largest batch of one merchant without a stop, up to the amount of the scope `ONE_PERSON`, on the Payout limits page of the settlement site, see [one person changes the limit of a merchant](#one-person-changes-the-limit-of-a-merchant). No page changes another limit.

In [the upgrade to 0.23.0](old-payouts-before-0-23-0.md#the-order-of-the-upgrade) this is the step after every service was replaced and before the stop is lifted. The migrations create no limit, no login and no access for an operator.

## The limits of a batch

One request changes one scope.

| Scope | Merchant ID | Amounts in won |
| --- | --- | --- |
| `TOTAL` | null | The amount of all batches in a verification round, then the unresolved amount across rounds |
| `DEFAULT` | null | The largest batch of a merchant without a value of its own |
| `MERCHANT` | the merchant | The largest batch of this merchant. It replaces the default, also when it is smaller |
| `ONE_PERSON` | null | The most that one person may set as the largest batch of a merchant |

- A limit nobody approved is zero, and the owner has approved no figure above zero yet.
- Both total amounts must be at least as large as the largest batch of every scope, or the request and the approval are refused, because such a batch could never leave. Raise the total first, and lower it last.
- The largest batch of a merchant, `DEFAULT` or `MERCHANT`, cannot be above 100,000,000,000 won, what banking-service sends in one transfer. The request is refused. This is a technical bound and no approved limit, and the total limits have none.
- `ONE_PERSON` starts at zero, and one person sets nothing while it is zero. It bounds what one person writes from then on and changes no limit that is stored: a merchant whose limit is above a lower `ONE_PERSON` keeps it. It cannot be above 100,000,000,000 won and has no other bound, so keep it at or below the totals.
- A lower limit leaves an open batch with its grant. A batch without one is refused until it fits.
- `payout_batch_wait` lists each merchant without a batch, with the reason, the start and the amount. A larger limit makes no batch by itself: the next request of the day does. `DRAFT_STOPPED` does not end with a limit, see [the check of a stopped batch](scheduled-jobs.md#check-a-stopped-batch-again). A batch is never split, so `OVER_THE_MAXIMUM` ends only with a larger limit, and the amount grows with each day. `TOO_MANY_PAYMENTS` says that more than 10,000 payments are ready. No limit and no action ends it yet, and the number grows with each sale. `HELD_BY_EVIDENCE` does not end with a limit, see [held batches](payouts-by-batch.md#held-batches).
- The end of a batch frees its unresolved amount and keeps its amount of the round. A hold counts it as unresolved again, also above the limit, and other merchants then wait for the room.

## Before a request

1. Check that payout control is enforced, a [global staff stop](payout-stop.md) is open and no instance of money-service 0.23.0 is left. Under the stop a reading of the ledger opens no round and leaves the control as it is, so none has to be waited for. A hold that 0.23.0 wrote refuses the approval with `no deciding run`, see [the first batches after a lift](payouts-by-batch.md#the-first-batches-after-a-lift). Keep the stop in place. Record the control incarnation and revision. A restore or a mixture of rounds calls for reconciliation before another request.
2. Use two individually authenticated database logins in the money database. Verify who owns each login. Never use a shared pool login, a service, a migrator or an administrator as either person. The database distinguishes logins. It cannot detect a person holding two accounts.
3. The database administrator grants only connection and schema usage plus execution of `public.request_payout_batch_limit(text,text,bigint,bigint[],text,text)` to the requester. The reviewer needs connection and schema usage, read access to `public.payout_batch_limit_request` and execution of `public.approve_payout_batch_limit(text)`. Limit read access to authorized reviewers. Grant neither caller table writes or execution of the internal helper. Revoke temporary access after verification.
4. Use a new transaction at `READ COMMITTED` for each operation. Bind parameters through the database client. Keep reasons and references free of credentials, account details and customer data.

## Request and approve

The requester calls `public.request_payout_batch_limit` with a unique request key, the scope, the merchant ID or null, the amounts, a reason and an evidence reference:

```sql
SELECT public.request_payout_batch_limit($1, 'TOTAL', NULL, ARRAY[$2, $3]::bigint[], $4, $5);
SELECT public.request_payout_batch_limit($1, 'DEFAULT', NULL, ARRAY[$2]::bigint[], $3, $4);
SELECT public.request_payout_batch_limit($1, 'ONE_PERSON', NULL, ARRAY[$2]::bigint[], $3, $4);
```

The reviewer reads the committed request in `public.payout_batch_limit_request` by its exact key. Check the requester, reference, reason, scope, merchant, `previous` and `limits`, incarnation, control revision, round and `base_version` against the authorization. Leave an incorrect request unapplied. Use a fresh key for a correction. Only after checking the stored values may the other person call `public.approve_payout_batch_limit` with that key. Save the committed receipt in the restricted change record.

Have the total approved before the largest batch is requested. A request above the total is refused, and an approval changes the version, so a request made before it is stale.

Approval writes the limit and one receipt together. It leaves reservations, unresolved usage, holds and the stop intact. A pending request has no effect.

## One person changes the limit of a merchant

money-service takes [a change of the largest batch of one merchant](../api-contract.md#post-ledgerpayout-limitsmerchantsmerchantid) from payment-service, for one staff member and without a stop. payment-service takes it from a settlement manager in the group `finance` or `risk` on [`POST /settlement/payout-limits`](../api-contract.md#post-settlementpayout-limits).

1. Open the Payout limits page of the settlement site, or follow the link Payout limit of a merchant that waits with `OVER_THE_MAXIMUM` or `LIMIT_NOT_APPROVED` on the Payout batches page of the admin console. Find the merchant by its number.
2. Read the limit and what the payout waits for. The amount is from the last run, at the time beside it, and grows with later sales. When it is above the most one person may set, the page has no form and the two logins change the limit.
3. Enter the new limit or choose the way back to the default, with a reason code, a reason and a reference. Compare Before and After and send it.
4. A raise needs a sign-in of the last 5 minutes. When the page says so, nothing changed: choose Sign in again, give the password, look at the change the page shows again and send it with Send this change. The page sends nothing by itself.
5. A raise sends nothing at once. The payout leaves after the next runs of `pay-merchants-by-batch` of a payout day.

Recent changes on the same page lists the changes of every merchant for a review afterwards.


- The new limit is at most `ONE_PERSON` and at most the smaller total. Back to the default is always taken. A limit above `ONE_PERSON` takes the two logins and the scope `MERCHANT`.
- Each change is a row of `payout_merchant_limit_change` with the staff member, the reason and the limit before and after. [The list of the changes](../api-contract.md#get-ledgerpayout-limitschanges) shows them together with the approvals of the two logins for a merchant, the newest first.
- A request of the two logins for a merchant is stale once one person changed that limit, because `previous` no longer fits. Make a new request.
- A lower total is refused while a merchant has a limit above it, whoever set that limit. Lower the limit of the merchant first.
- After 503 `PAYOUT_LIMIT_NOT_CONFIRMED` the limit may have changed. The page keeps what was entered and offers Send the same change again, which goes under the same `commandKey`. Or look for the key it shows in the changes of the merchant. Another input is a new change, and the page forgets the key when it is closed or shows another merchant.
- 403 `FRESH_SIGN_IN_REQUIRED` means that payment-service sent nothing to the ledger. The page keeps the change, its `commandKey` and whether an earlier send got no clear answer in the session storage of the tab, for 10 minutes and for the same staff member, and removes it when it is sent, changed, older or of another person. It keeps no token. A lowering is never asked for a sign-in, so a limit can be lowered at once in an incident. A sign-in that took more than 5 minutes is asked for again.
- The 5 minutes are counted from `auth_time` of the token by the clock of payment-service. A host of payment-service whose clock runs more than 5 seconds behind Keycloak refuses every raise, and one that runs ahead shortens the 5 minutes: check the clocks when every raise answers `FRESH_SIGN_IN_REQUIRED` right after a sign-in.
- To stop what one person may do, have the two logins set `ONE_PERSON` to zero. The limits that are stored stay.

## The limits of payouts that were sent one by one

`payout_budget_limit` holds limits for payouts of one payment. This release sends nothing under them, reads none of them and no release wrote a row. 0.23.0 let a limit of a batch go above zero only while all of them were zero and none of those payouts was unresolved. Since migration `0116` the approval of a limit of a batch asks neither: migration `0115` refuses a database with one of them above zero and drops what could raise it, and migration `0116` refuses one with [an unresolved payout](old-payouts-before-0-23-0.md#the-migration-of-money-service-0240).

Migration `0115` dropped the two functions that changed them. It ends with `OLD_PAYOUT_LIMITS_ABOVE_ZERO` and drops nothing while one is above zero. Keep money-service on 0.23.0, lower the limit by [the page of 0.23.0](https://github.com/chrysaor/jaypay-rs/blob/v0.23.0/docs/runbooks/payout-budget-limits.md#the-limits-of-payouts-that-were-sent-one-by-one), and run the migration again.

## Retry and rollback

After a timeout or a lost commit answer, roll back any failed transaction. Retry the same operation as the same login with exactly the original inputs. A committed replay returns the historical result. Ask the authorized database administrator to compare the latest receipt version with the current total and merchant limits and recorded usage. Neither operator needs direct access to those tables. For a stale version, obtain a new review. Do not change the key to bypass an unknown result.

Keep payouts stopped during rollback. The database administrator revokes temporary access, ends active operator sessions and reconciles committed receipts with the requests, limits and usage. Preserve both history tables and the migration. Use a new approved request to lower limits. Never delete a reservation or edit a round by hand. If the control incarnation changed, follow [control recovery](payout-control-incarnation.md) and keep the stop in place.

See [the two logins](../decisions/archive/0.23.0/0244-two-logins-for-a-payout-limit.md), [the change by one person](../decisions/0335-one-person-changes-the-largest-batch-of-one-merchant-up-to-an-amount-two-people-set.md), [the limits of a batch](../decisions/archive/0.23.0/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) and [the reservation tests](../testing.md#models).
