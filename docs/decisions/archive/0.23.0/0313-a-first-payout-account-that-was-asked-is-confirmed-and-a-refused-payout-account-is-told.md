# 0313. A first payout account that was asked is confirmed, and a refused payout account is told

## Release

0.23.0

## Status

accepted

## Context

The payout account page of the merchant console is written and not open, [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). Before it opens, what it shows has to be true.

A refused merchant names its first payout account with `PUT /merchants/{merchantId}/payout-account`, [0312](0312-a-seed-fixes-the-first-payout-account-and-a-refused-merchant-names-its-own.md). payment-service asked banking-service and ended its row of `first_payout_account` after the answer. When banking-service kept the account and the answer was lost, or payment-service stopped in between, the row stayed `REFUSED`. 0312 accepted this because the same request ends the row. The page cannot send it: after a reload it reads the account at banking-service, shows the form of a change, and no longer has what the merchant typed. So the row stayed `REFUSED` for good and `GET /merchants/{merchantId}` said so.

payment-service runs as several instances, banking-service may commit after its caller gave up, and a merchant may send two accounts at once.

The page also showed a payout account the bank takes no payout to as any other. The ledger knows it: money-service answers `NEW_ACCOUNT_NEEDED` when the last batch the bank refused for its account went to the account payment-service asks with, by `payout_batch_reservation.account_id`, or when returned money came back from it. It decides this for an `accountId`, which payment-service reads at banking-service in the same run, and not for a revision of the designation. payment-service keeps the answer of the last run in `payout_batch_wait`, without the account, and only the staff reads it.

## Options

For the row of a request whose end is not known:

1. Leave it, and let an operator end such rows.
2. Read banking-service at every read of a merchant, option 3 of 0312.
3. Let the job read banking-service for every `REFUSED` row at every run.
4. Commit on the row that the merchant asks, before banking-service is asked, and let the job read banking-service only for the rows that keep the mark.

For the mark of option 4:

5. One timestamp, set by a request and cleared by a refusal.
6. A token of the request, cleared only by the request that set it.
7. A count of the requests that are not known to have ended without an account.

For a marked row banking-service holds no account for:

8. Clear the mark when it is older than the longest a request can take.
9. Keep the mark and read again at every run.

For how the merchant reads that the bank takes no payout to its account:

10. A route of money-service for the merchant.
11. payment-service asks money-service at every read of a merchant.
12. The row of `payout_batch_wait` in payment-service, with the account the run asked with, in the read of a merchant that the page already makes.

For how the notice leaves after a change of the account:

13. Compare `designatedAt` of the account with `noted_at` of the wait.
14. Keep the account of the wait and compare it with the account of now.

## Decision

Options 4, 7 and 9, and 12 and 14.

- Payment migration `0078` adds `merchant_asks_open` and `merchant_asked_at` to `first_payout_account`. A check holds that the count is above 0 only on a `REFUSED` row that has the time.
- A request adds one to the count and sets the time with one `UPDATE ... WHERE outcome = 'REFUSED'`, committed before banking-service is asked, and no transaction is open during the call.
- A request takes its one away only after an answer of banking-service that is certain to have kept nothing and that this service reads as such: what the bank says about the account, and 409 `OLD_PAYOUT_SENDER_NOT_CLOSED`. Everything else leaves it: no answer, an answer that cannot be read, any other status, and a stop of payment-service at any point.
- The statement that ends the row sets the count to 0.
- After the rows it hands over, the job `designate-first-payout-accounts` reads `GET /banking/payout-accounts/{merchantId}` for each row with a count above 0. With a payout account of that merchant it ends the row as the request would have: `DESIGNATED` with `merchant_named_at`. With 404 `PAYOUT_ACCOUNT_NOT_DESIGNATED`, no answer or an answer it cannot read it changes nothing. It sends no designation, so no account is ever named in the place of the merchant. payment-service already calls this route for the batches.
- No alert is added. The rows are listed by a query of the runbook, and the run is in the record of the job.

What was weighed:

- An account banking-service commits after the answer was lost: the mark is not cleared by a read that finds nothing, so a later run finds the account. Option 8 would conclude from a clock what only banking-service knows, and a wrong guess brings the fault back.
- Two requests at once, and the end of an older request against the mark of a newer one: a request takes away only the one it added. With option 5 the refusal of one request clears the mark of another whose answer was lost. With option 6 the second request overwrites the token of the first, and the refusal of the second then clears a mark the first still needs. The count is above 0 exactly while one request may have been kept without this service knowing, which is all the job needs.
- A stop between the mark and the call leaves a mark for a request banking-service never saw. The job reads, finds nothing and reads again. The row is `REFUSED`, which is true.
- The job and a request that end the same row both run `UPDATE ... WHERE outcome = 'REFUSED'`, and one of them changes it.

For the refused payout account:

- Payment migration `0079` adds `account_id` to `payout_batch_wait`, null for a row of before and for a reason payment-service found itself. A wait the ledger answered keeps the account the run asked the ledger with.
- `GET /merchants/{merchantId}` answers `newPayoutAccountNeeded` with `accountId` and `since` when the row of the merchant has the reason `NEW_ACCOUNT_NEEDED` and an account, from the same statement that reads the merchant. No service calls another for it, and no route is new.
- The page shows the notice only when that `accountId` is the one of the payout account it shows. A change to another account takes it away at once, although the row stays until the next run. After a change back to the refused account the ledger refuses again, and the page says so while the row of that account is still there, or else from the next run on.
- When the read of the merchant fails, the page shows the account and the form and says that it could not check. It does not show an account as taken by the bank because nothing was read.
- The ledger, the batches and what money-service answers did not change.

Option 10 needs a route through the gateway into the ledger and a rule for who reads it. Option 11 puts a call into every read of a merchant, as option 2 does. Option 13 compares the clocks of two databases.

Option 1 leaves a state nobody follows. Option 2 puts a call to another service into every read of a merchant. Option 3 needs no column, but reads banking-service every minute for every merchant that was ever refused, most of whom never asked.

## What we gave up

- Until the run that reads, at most about a minute, a row whose request was kept still says `REFUSED`.
- A row whose request was lost and not kept keeps its count until the merchant names an account that is kept, and costs one read a minute until then. A later refusal does not clear it, because it takes away only its own one. The number of such rows grows only with lost answers and stops of the service.
- The confirmation runs only on an instance with `PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS` on, because the job runs only there.
- 503 `BANK_HOLIDAYS_NOT_LISTED` and other refusals of banking-service that this service does not read are treated as not known, although banking-service kept nothing. They cost reads and nothing else.
- Two columns and a partial index on `first_payout_account`.
- The notice is as old as the last run of `pay-merchants-by-batch`: it appears with the first run after the refusal, and it does not appear while the payouts by batch are switched off or every merchant is stopped, because no row is written then.
- The merchant reads `NEW_ACCOUNT_NEEDED` only while it is the reason the ledger gives. The ledger names one reason, and a hold, an unfinished batch or a debt of the merchant come first.
- An instance of before this change that writes the row of a merchant again leaves the `account_id` of the last instance of now. A row written only by such an instance has none, and the merchant reads nothing.

## When to decide again

When the rows that keep a count become many, which the query of the runbook shows. Then banking-service has to say for one request whether it was kept, by a key of the request, and the count is replaced by it. And when a merchant has to read more than this one reason of why it is not paid, or has to read it sooner than the next run: then the reasons get a read of their own.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The first account a merchant names](../../../api-contract.md#put-merchantsmerchantidpayout-account), [the read of a merchant](../../../api-contract.md#get-merchantsmerchantid), [why a merchant waits](../../../runbooks/payouts-by-batch.md#why-a-merchant-waits), [the states](../../../flow-states.md#the-first-payout-account-of-a-merchant), [the runbook](../../../runbooks/payouts-by-batch.md#the-seed-of-the-payout-accounts)
