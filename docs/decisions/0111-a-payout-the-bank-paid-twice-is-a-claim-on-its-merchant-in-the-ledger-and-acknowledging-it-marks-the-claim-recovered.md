# 0111. A payout the bank paid twice is a claim on its merchant in the ledger, and acknowledging it marks the claim recovered

## Release

0.17.0 (unreleased)

## Status

accepted

## Context

A person can close a payout as not paid while the bank does not answer, and the next run sends a new attempt. When the bank then pays the closed one too, the merchant holds the money of one payment twice. payment-service named that as `CLOSED_BUT_PAID` and held the payouts of the merchant, but the ledger recorded one payout, so its `BANK` account was above the balance of the bank by the second transfer, and nothing said who owed it. A remittance refunded ahead of the bank already kept a `RECOVERABLE` claim in `PAID_AHEAD_OF_BANK`, and that claim stayed there after the money was claimed back. [#426](https://github.com/chrysaor/jaypay-rs/issues/426) asks for both to be recorded.

## Decision

- The ledger keeps one payout for each payment. The second transfer is a claim: `POST /ledger/bank-claims/paid-twice` debits `PAID_AHEAD_OF_BANK` and credits `BANK` once, under the request id of the closed payout, and `bank_claim` keeps it as `RECOVERABLE` with the kind `PAYOUT_PAID_TWICE`, its payment and its merchant. It is refused unless the ledger confirmed the payout of that payment with that amount to that merchant.
- payment-service asks for it in each run for a payout that is `CLOSED_BUT_PAID` while another payout of its payment moved money, and sets `claim_booked_at` once the ledger answered. A payout the bank paid once after its close is the payout of its payment and no claim.
- A claim has the new status `RECOVERED`. `POST /ledger/bank-claims/recover` debits `BANK` and credits `PAID_AHEAD_OF_BANK` once and records the staff member, the reason and the evidence in `review_action` as `RECOVER_BANK_CLAIM`.
- No new action for a person: the acknowledgement of a payout paid twice in payment-service and of a remittance refunded but paid in remittance-service, which already require the evidence, call it first and change nothing while the ledger has not marked the claim. The Payouts page and the review list of remittances stay the lists of what waits.
- The close of a payout as not paid stays as decision 0077 left it: a second person approves it above the limit.

## What we gave up

- The ledger takes the word of one person that the money came back. No second person approves it. The daily comparison of the `BANK` account with the balance of the bank shows a recovery that did not arrive, a day later.
- The claim is on the books only after the ledger confirmed the payout of the payment, so for a run or two the second transfer is in neither.
- A claim that will never be paid back has no write-off yet. It stays `RECOVERABLE`.
