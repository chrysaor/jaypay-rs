# 0255. The walk of the journal hands the entries of payouts to the list of the payouts

## Release

0.23.0

## Status

accepted

## Context

The pass of payment-service judges the payout of a payment while the payment is in `payment_ledger_late_payout`, [0251](0251-the-pass-over-the-payments-judges-their-payouts-and-a-payout-that-started-waits-in-a-list.md). Only payment-service put a payment there, when it started the payout. What the ledger books by itself was seen late or never: an entry of a payout for a payment that started none, a second transfer of the bank, its recovery or a return after the payout agreed waited for the lap over the old payments, [0253](0253-the-old-payments-are-read-again-in-a-lap-at-the-end-of-each-pass.md), and an entry of a payout for a payment that does not exist was seen by nothing, because the lap reads only payments that exist.

The walk of the journal, `GET /ledger/payment-entries`, reads every entry and told only those of payments and refunds. Instances of 0.22.0 walk with the same endpoint during a rollout, and take every entry in `entries` for the debit of a payment.

The keys of a payout were read in the code that writes them, `Entry` of money-service: `payout:<id>`, `confirmed:payout:<id>`, `returned:payout:<id>`, `confirmed:payout:<id>:again:<requestId>` and `recovered:<requestId>`. The last one does not name the payment and is also the key of the recovery of a refund paid ahead of the bank. Only the bank claim of the request says which it is.

## Options

For how the ledger tells the entries:

- In `entries`, with the others. 0.22.0 would make each a `DEBIT_WITHOUT_A_PAYMENT`.
- In a field of their own, which a caller that does not know it does not read.
- With a count beside it, like `countedOfPayments`, from a second query. The two counts today share one SQL rule with the page. The keys of a payout are read in Rust, so a second query would repeat the rule in SQL.

For an entry whose key begins like one of a payout and names no payment:

- Leave it out. Nothing would ever see it.
- A finding of a new kind, or `ENTRY_OF_A_PAYOUT_NOT_MADE` with the key of the entry. Both need a migration, because a `CHECK` of `payment_ledger_finding` allows the key of an entry on two kinds only, and 0.22.0 cannot read a kind it does not know.
- `DEBIT_WITHOUT_A_PAYMENT` of the entry, which is asked for again and cleared like the others.

## Decision

- `GET /ledger/payment-entries` answers `payoutEntries`, the entries of the page whose key is one of a payout, each with `paymentId`. Only the key decides, and the lines do not. A `recovered:<requestId>` is one when a bank claim of the kind `PAYOUT_PAID_TWICE` has that request, and its payment is that of the claim, read in the transaction of the page. A key that begins like one of a payout and names no payment is told with the `paymentId` `null`.
- Nothing else of the answer changes: an entry of a payout is in `entries` or `refundEntries` exactly when it was before, and no count covers the new list. A test compares the page with and without the field.
- payment-service reads a page without the field as before and hands nothing over. A field that is there and not in the form of the contract is no answer, and entries in it that are outside the page, out of order, twice, or more than the page read make the page a wrong one, which stops the walk at its place.
- The step of the walk puts every payment that `payoutEntries` names into `payment_ledger_late_payout`, in the transaction that moves the place, whether the payment exists and whatever the pass compares. No table and no column is added.
- The rules of [0251](0251-the-pass-over-the-payments-judges-their-payouts-and-a-payout-that-started-waits-in-a-list.md) judge it, in the same pass: looking back for a payment up to `compare_from` and for one that does not exist, comparing for a newer one. A payment that does not exist is an `ENTRY_OF_A_PAYOUT_NOT_MADE` of its id while the ledger keeps a payout of it, and leaves the list when the ledger keeps none.
- An entry of a payout that names no payment is a `DEBIT_WITHOUT_A_PAYMENT` of the entry, with a `paymentService` that says that the ledger gives no payout this key. It is asked for again each pass. While the ledger that answers tells no `payoutEntries`, the finding stays and counts in `entries_not_asked`.
- Nothing is stopped by any of this.

## What we gave up

No count proves that `payoutEntries` is complete. A page that lost or repeated entries still shows by `read` and `counted`, and a rule that takes a payout for something else does not.

A finding about a payout has the kind of a debit when its key names no payment, and only its text says so. An instance of 0.22.0 that asks for the entry again clears it, and nothing opens it again.

The entries of payouts that an instance of 0.22.0 walked, or that a money-service before 0.23.0 told, are passed for good. Nothing records which part of the journal that is, and nothing walks it again.

Every payout is read once more by the pass that walks its entries, also when it already agreed. A payment that does not exist stays in the list with its finding for as long as the ledger keeps its payout, and a `PAID` payment whose payout did not start stays without one, and every pass asks about them.

A second transfer booked without a bank claim is handed over and not told by `POST /ledger/payment-records`, so it is read and not found. A `recovered:<requestId>` without a claim is not taken for an entry of a payout.

## When to decide again

When a walk of the whole journal from its first entry is wanted for the part 0.22.0 walked, when the list grows by payments that never leave it, or when 0.22.0 is no longer the oldest release to go back to and the kind of the finding can change.

## Links

- [#899](https://github.com/chrysaor/jaypay-rs/issues/899)
- [Contract](../../../api-contract.md#get-ledgerpayment-entries)
- [States](../../../flow-states.md#check-of-the-payments-against-the-ledger)
- [Runbook](../../../runbooks/payments-against-the-ledger.md#a-payout-differs)
- [Limits](../../../limitations.md#payment-service)
