# 0312. A seed fixes the first payout account and a refused merchant names its own

## Release

0.23.0

## Status

accepted

## Context

A row of `first_payout_account` is written only by an admission, and only while `PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS` is on, [0296](0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md). Every merchant of before the switch has none, so the batches, which pay only to a payout account, would pay none of them after the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). The third plan of the cutover, approved by the owner on 2026-12-31, moves them once, from the funding account each is paid to at the cutover, with the source `SEED`, and never takes another account in place of one that cannot be moved.

A row that ended `REFUSED` had no way on: the states said that the merchant names its account itself and that there was no route for it. banking-service has the first designation with the source `MERCHANT` since [0311](0311-a-payout-account-is-designated-only-after-the-old-sender-is-closed.md), but only a service may call it, and its answers are written for a service: 409 `PAYOUT_ACCOUNT_CHANGED` tells the reader to send `expectedRevision`, which a first designation does not have, and 409 `OLD_PAYOUT_SENDER_NOT_CLOSED` names a part the merchant never sees.

payment-service runs as several instances, and during the rollout of the switch some have it on and some off.

## Options

For what a seed keeps:

1. A table of the runs of the seed, with a row for each page.
2. The run, the staff member and the reason on the row of `first_payout_account` the seed writes.

For the row after the merchant named its account:

3. Leave the row `REFUSED` and ask banking-service at every read whether the merchant has an account.
4. A third outcome for a row the merchant ended.
5. End the row as `DESIGNATED` and keep when the merchant did it.

## Decision

Options 2 and 5.

- `POST /payment/payout-accounts/seed` takes the role, the `runId` and the reason of the handover of a payout, and writes them on each row, as `old_payout_handover` does. Payment migration `0077` adds `seed_run`, `staff`, `reason_code`, `reason` and `reference`, and a row has them exactly when its source is `SEED`. A table of runs would be a second place for the same five facts and one more thing to remove after the cutover. What a page did is in its answer, and what the seed did in all is counted from the rows.
- A request is one page of the admitted merchants by their number. A member that was not admitted is not read. A merchant with a row is passed over. For the others banking-service is asked for the current funding account with no transaction open, and the row is written with `ON CONFLICT DO NOTHING`. So the row that was written first stays, whether by another instance, another run or an admission, and one merchant has one row with one source and one registration.
- A merchant without a valid funding account gets a row that is `REFUSED` with `NO_FUNDING_ACCOUNT` and no registration, so `account_registration` may be null on a refused row, and stays null after the merchant named its payout account. The merchant is then on the same path as any refused merchant, and is not asked about again.
- A merchant banking-service does not answer about gets no row and is counted as skipped. Only 404 and an account that is not valid mean that there is none. The operator sends the pages again until nothing is skipped, and a query for admitted merchants without a row closes the seed.
- An instance with the switch off answers 409 and seeds nothing. The seed is thereby also the check that an instance has the switch on. An admission that an instance with the switch off takes during the rollout has no row, and the next run of the seed fixes it.
- `PUT /merchants/{merchantId}/payout-account` is taken only from the merchant itself on the customer site and only while its row is `REFUSED`. A merchant without a row or with an open row is told to wait, so that the merchant and the job do not race for the first designation, and a merchant whose registered account was designated is sent to the change of a payout account, which waits and notifies as a change does.
- payment-service asks banking-service with no transaction open and then ends its row with one `UPDATE ... WHERE outcome = 'REFUSED'`: `outcome` `DESIGNATED`, `concluded_at` and `merchant_named_at`. `last_answer` keeps why the registered account was refused. The row is ended when banking-service kept the account and when it says that the merchant already has another one, because in both the merchant has a payout account.
- `GET /merchants/{merchantId}` answers `payoutAccount` with `state` `WAITING`, `DESIGNATED` or `REFUSED` and the reason, from the row alone, and leaves it out without a row. After the merchant named its account it answers `DESIGNATED`. The account itself is read at banking-service, which is its one home.
- A row whose `merchant_named_at` is set lets the same request through to banking-service again. So a request whose answer was lost, or one after which payment-service stopped before the `UPDATE`, is sent again and ends the same: 200 for the account that was kept, and the row is ended then. Another account answers 409 with the account that is kept, masked.
- The refusals of banking-service are answered in the words of this request. `PAYOUT_ACCOUNT_CHANGED` becomes 409 `PAYOUT_ACCOUNT_ALREADY_DESIGNATED` with `payoutAccount`, because the merchant has to see which account is kept, and its number is masked as everywhere. `OLD_PAYOUT_SENDER_NOT_CLOSED` becomes 409 `PAYOUT_ACCOUNTS_NOT_OPEN`. What the bank says about the account keeps its code with a sentence about a payout account. Everything else, also an answer that cannot be read, is 503 `PAYOUT_ACCOUNT_NOT_ANSWERED` and leaves the row as it is.
- banking-service did not change.

Option 3 puts a call to another service into every read of a merchant and makes the read fail with it. Option 4 widens a column that the job, the checks and the states read for a difference that one timestamp carries.

## What we gave up

- Between the answer of banking-service and the `UPDATE`, a stop of payment-service leaves a row `REFUSED` for a merchant that has a payout account. No money follows this row, and the same request or another account of the merchant ends it, but until then the merchant reads `REFUSED`.
- A row that is `DESIGNATED` with `merchant_named_at` says that the merchant has a payout account and not which one. A reader that needs the account asks banking-service.
- `account_registration` is no longer `NOT NULL`. A check holds that only a refused row, and one its merchant named the payout account of, may be without it.
- The merchant of an open row cannot name another account while banking-service does not answer the job. It waits for the job, or for an operator.
- The seed does not say which merchants it skipped. The query of the runbook lists them.
- The five columns of the seed stay after the cutover, as the record of who moved each merchant.

## When to decide again

When a merchant has to name its first account before the job decided, for example because banking-service refuses the job for long. Or when the customer site shows the payout account next to the state and one read for both is wanted.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The seed](../../../api-contract.md#post-paymentpayout-accountsseed), [the first account a merchant names](../../../api-contract.md#put-merchantsmerchantidpayout-account), [the read of a merchant](../../../api-contract.md#get-merchantsmerchantid), [the states](../../../flow-states.md#the-first-payout-account-of-a-merchant), [the runbook](../../../runbooks/payouts-by-batch.md#the-seed-of-the-payout-accounts)
