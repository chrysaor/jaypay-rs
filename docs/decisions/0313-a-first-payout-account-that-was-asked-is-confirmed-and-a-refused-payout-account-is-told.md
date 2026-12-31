# 0313. A first payout account that was asked is confirmed, and a refused payout account is told

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The payout account page of the merchant console is written and not open, [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). Before it opens, what it shows has to be true.

A refused merchant names its first payout account with `PUT /merchants/{merchantId}/payout-account`, [0312](0312-a-seed-fixes-the-first-payout-account-and-a-refused-merchant-names-its-own.md). payment-service asked banking-service and ended its row of `first_payout_account` after the answer. When banking-service kept the account and the answer was lost, or payment-service stopped in between, the row stayed `REFUSED`. 0312 accepted this because the same request ends the row. The page cannot send it: after a reload it reads the account at banking-service, shows the form of a change, and no longer has what the merchant typed. So the row stayed `REFUSED` for good and `GET /merchants/{merchantId}` said so.

payment-service runs as several instances, banking-service may commit after its caller gave up, and a merchant may send two accounts at once.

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

## Decision

Options 4, 7 and 9.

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

Option 1 leaves a state nobody follows. Option 2 puts a call to another service into every read of a merchant. Option 3 needs no column, but reads banking-service every minute for every merchant that was ever refused, most of whom never asked.

## What we gave up

- Until the run that reads, at most about a minute, a row whose request was kept still says `REFUSED`.
- A row whose request was lost and not kept keeps its count until the merchant names an account that is kept, and costs one read a minute until then. A later refusal does not clear it, because it takes away only its own one. The number of such rows grows only with lost answers and stops of the service.
- The confirmation runs only on an instance with `PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS` on, because the job runs only there.
- 503 `BANK_HOLIDAYS_NOT_LISTED` and other refusals of banking-service that this service does not read are treated as not known, although banking-service kept nothing. They cost reads and nothing else.
- Two columns and a partial index on `first_payout_account`.

## When to decide again

When the rows that keep a count become many, which the query of the runbook shows. Then banking-service has to say for one request whether it was kept, by a key of the request, and the count is replaced by it.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The first account a merchant names](../api-contract.md#put-merchantsmerchantidpayout-account), [the states](../flow-states.md#the-first-payout-account-of-a-merchant), [the runbook](../runbooks/payout-sender-cutover.md#the-seed-of-the-payout-accounts)
