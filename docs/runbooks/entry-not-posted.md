# Entry not posted

money-service did not post an entry of the ledger, so the payment, the top-up or the change it stands for is not in the ledger. `EntryNotPosted` fires while a row of `entry_not_posted` is open. `GET /ledger/entries-not-posted` lists each with the key of the entry, the reason, where it was met and how often, and so does Entries not posted under Ledger in the admin console, where an operator closes a row with its reason and evidence.

## What the callers do

payment-service and remittance-service void a debit or a credit that meets it under its request id and stop sending it, see [0150](../decisions/archive/0.19.0/0150-a-caller-voids-a-change-the-ledger-cannot-post-and-stops-sending-it-again.md). What waits for a person once the defect is fixed:

- A payout: a run of `pay-merchants-by-batch` holds the payment with `LEDGER_REFUSED` and asks the ledger for it again in each run, so nothing waits for a person. A payment that the sender of 0.22.0 held with `ENTRY_NOT_POSTABLE` is different: no run asks the ledger for it again. Settle it again on the Unpaid payments page: that takes the hold away and moves no money, and the next run of `pay-merchants-by-batch` quotes the payment again, see [the unpaid payments](payout-stop.md#the-unpaid-payments-and-the-actions-on-a-payout).
- A refund of a payment: it stays `REQUESTED` with `ledgerDefectAt` in `GET /settlement/refunds?status=REQUESTED`, and its payment is not paid out, nor any payout of the merchant for a refund after the payout. Ask again. It cannot be closed, so fix the defect first.
- A refund of a remittance: it is listed with `refundRefusal` `ENTRY_NOT_POSTABLE`. Try again, or close the refused refund, which asks the ledger first.

Close the row of `entry_not_posted` once these are done.

## A reason other than `KEY_OF_ANOTHER_ENTRY`

The code built an entry that cannot be posted. Find the builder of that entry and fix it, then close the row with a reason once what the entry stood for is settled.

## `KEY_OF_ANOTHER_ENTRY`

The builder is right, and another entry holds its key with other lines. Before 0.20.0, [#569](https://github.com/chrysaor/jaypay-rs/issues/569), the hold and the release of a top-up were posted under `{requestId}-held` and `{requestId}-released`, so a balance change whose request id ends like them can have taken that key first. Since 0.20.0 they are posted under `held:{requestId}` and `released:{requestId}`, which no request id can take, and a top-up held before keeps its hold under the old key.

1. Read the lines under the key: `SELECT account_type, account_owner, amount FROM ledger_line WHERE entry_key = $1`.
2. Find the top-up whose entry it is, the request id after `held:` or `released:`, or before `-held` or `-released`, and its state in `wallet_change`.
3. Settle that top-up with the bank by hand and keep the reference.
4. Close the row with the reference.

wallet-service sends the step of a top-up again, so a closed row of a top-up opens again with the next attempt and the alert fires again. A top-up that met this before 0.20.0 posts its release under `released:{requestId}` once 0.20.0 runs, so its next attempt goes through. A request answers 500 `ENTRY_NOT_POSTABLE` once for each attempt and leaves no step behind.

A release of a top-up posted without its hold, which the code before 0.19.0 could do when a change took the key of the hold, leaves the suspense account of the top-up below 0. Nothing corrects the ledger yet, see [#34](https://github.com/chrysaor/jaypay-rs/issues/34). Report it with the key.

To look for top-ups a cluster may have met before 0.19.0: `SELECT request_id FROM wallet_change WHERE request_id LIKE '%-held' OR request_id LIKE '%-released'`, and for each, read the lines under the key as in step 1.
