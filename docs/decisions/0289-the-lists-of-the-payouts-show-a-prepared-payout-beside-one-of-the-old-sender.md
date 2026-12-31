# 0289. The lists of the payouts show a prepared payout beside one of the old sender

## Release

0.23.0 (unreleased)

## Status

superseded by [0319](0319-a-batch-is-one-payout-in-the-lists-the-report-and-the-alert.md)

## Context

A payout of the new way is a claimed row of `payout_preparation`, sent by banking-service and proven by the ledger, [0241](0241-settle-a-prepared-payment-on-ledger-evidence.md). It has no row of `payout`. `GET /settlement/payouts`, its export and `GET /merchants/{merchantId}/payouts` read `payout` only, so a staff member and a merchant saw no payout of the new way at all, neither one that waits nor one the bank paid. The unpaid payments said `PAYOUT_UNCONFIRMED` with no payout next to it.

The database of payment-service knows of a prepared payout the payment, the merchant, the amount, the id of the account registration at banking-service, when it was claimed, and, once the ledger proved it, the transaction of the bank and the return. It does not know the name of the bank or the account number, why the ledger holds a payout back, or that the ledger closed it, [0286](0286-payment-service-reads-that-the-ledger-closed-a-payout-and-takes-it-to-no-sender.md).

## Options

For the order of one list with both kinds:

- Merge the two by time. `payout` pages by `payout_id` and a preparation by `payment_id`, so a merge needs a mark of a time and an id, an index by time on each table and, for the merchant, the merchant in `payout_preparation`.
- Show the prepared payouts first and the payouts of the old sender after them, each in the order its key already gives.

For what a waiting payout says:

- Tell why the ledger holds it back: a stop, a verification of the round, a limit that is missing or used up. banking-service gets a 409 without a body from the ledger for all of them and passes a 409 without a body on, and payment-service stores nothing of it. No route reads a limit.
- Say that the payout is prepared and has no outcome, and name on the page what it can wait for.

## Decision

The second of each, with no new column.

An item of the two lists is a payout of the old sender or a claimed preparation. A preparation that is not claimed is not a payout and is in neither list. A payment has a claimed preparation or payouts of the old sender and never both, because a payment with a claimed preparation never starts a payout of the old sender, so no payment is listed or counted twice. The tests in `tests/payouts_of_both_senders.rs` hold that for every page size from 1 to 7, for the export and for its count.

A page holds the prepared payouts first, newest first by `paymentId`, and then the payouts of the old sender, newest first by `payoutId`. The mark of a page keeps its type for a payout of the old sender: `nextBefore` is the `payoutId` as a number, as before, when the next row is a payout of the old sender, and the string `prepared-<paymentId>` when it is a prepared payout. `before` takes both. Anything else answers 400 `INVALID_PAGE`. An environment without a prepared payout, which is every environment until `PAYMENT_PREPARE_PAYOUTS` is on, so gets the answers it got before with new fields only: the tests of the two lists from before this decision pass unchanged, and `without_a_prepared_payout_the_lists_answer_as_before_with_new_fields_only` holds the whole answer. A page stays between 1 and 200 rows.

A prepared payout has the statuses that exist: `UNCONFIRMED` until the ledger proved a movement, with `notPaidReason` `PAYOUT_UNCONFIRMED` for the merchant, and `PAID` from then on. A return is no status: the staff list carries `returnNumber` and the merchant list `returned`. Under every other status the list has no prepared payout. `requestId` is `settlement-<paymentId>`, the key of its one transfer, `attempt` is 1, `requestedAt` is when it was claimed and `answeredAt` is when the payment settled. `payoutId`, `publicId`, `bankName` and `bankAccountNumber` are null, which they are for a prepared payout only. The staff list names `accountRegistration`, the id of the registration at banking-service, `transactionNumber` and `returnNumber`. No action of `/settlement/payouts/{payoutId}` takes a prepared payout, and the page offers none.

An unpaid payment answers `payoutPrepared`, true while the payment has a claimed preparation without an outcome and no payout of the old sender. The pages say what such a payout can wait for and that they cannot tell which.

Migration 0066 adds the partial index `payout_preparation_without_an_outcome` on `payment_id` where the row is claimed and has no transaction. Once the new sender is on, nearly every row has a transaction, and the page of the unconfirmed ones would read the primary key backwards to its end to find the few without one. The page of the paid ones and the list of a merchant are served by the primary key and by `payment_of_merchant`. The table is nearly empty when the migration runs.

With 0.22.0 in the same environment: the schema only gains an index. While no payout is prepared, a site of 0.22.0 and a client of a merchant read the lists of this payment-service as before, and the sites of this release read the answers of a payment-service of 0.22.0, which lack the new fields: their schemas take a mark that is a number or a string and take the new fields as optional. A site of 0.22.0 or a client that reads `nextBefore` as a number and `payoutId` as never null fails on a page that holds a prepared payout or ends before one, and a list holds one only where `PAYMENT_PREPARE_PAYOUTS` is on.

## What we gave up

- The list is not in order of time while both senders have payouts: every prepared payout stands before every payout of the old sender. It is in order of time again once the old sender is gone.
- `nextBefore` has two types, a number and a string, so that nothing breaks before the new sender is on. Once it is on, a client of a merchant must read the string mark and a `payoutId`, a `bankName` and a `bankAccountNumber` that are null for a prepared payout.
- A prepared payout shows no bank and no account number.
- Nobody sees on a page why the ledger holds a payout back, and a payout the ledger closed looks like one that waits. Neither happens while the new sender is off, so both are left for the limits of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073).

## When to decide again

When the limit of a round is above zero and payouts wait for it in numbers, when a refused payout is sent again under a new key in 0.24.0, or when the old sender is deleted and the mark can be one id again. Two choices are open for then:

- The reason a payout waits: banking-service passes the reason of the ledger on in the body of its 409 and payment-service writes it to a new column of `payout_preparation` in every run, or money-service gets a route that reads the limit and the reservation and the pages read it.
- The bank and the account number of a prepared payout: a call to banking-service for each page, or a copy of the two in `payout_preparation` at the claim, as `payout` has.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The payouts of the settlement](../api-contract.md#get-settlementpayouts)
- [The payouts of a merchant](../api-contract.md#get-merchantsmerchantidpayouts)
