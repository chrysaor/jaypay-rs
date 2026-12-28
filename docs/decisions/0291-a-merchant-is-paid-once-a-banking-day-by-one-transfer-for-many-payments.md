# 0291. A merchant is paid once a banking day by one transfer for many payments

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

Both senders make one transfer for one payment, soon after the payment. [0272](0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md) fixed that for the new sender: one payment, one key. A merchant with a thousand sales gets a thousand credits, and each is a request, a reservation and a receipt.

An outside design kept the ledger of a payout as one entry for the whole day too. A review compared it with the code of `main` at `56da6db3` and of 0.22.0. It found that the list of the day would have to travel between two services in pages, that the side of a refund would have to be judged anew, and that 0.22.0 could not read the new entry. The design pointed out, and the review confirmed, that banking-service refuses more than 10,000,000 won in one payout, which the sales of a day pass easily.

## Options

1. Keep one transfer for each payment.
2. One entry of the ledger and one transfer for the day of a merchant.
3. One entry of the ledger for each payment as today, and one transfer for many of them.

For a day the bank refused: close it until 0.24.0 as 0272 says, give the same batch a second key, or put its payments into the next batch.

## Decision

Option 3, with the payments of a refused batch in the next one. On 2026-12-28 the owner approved these six:

| # | Approved |
| --- | --- |
| 1 | The ledger keeps a payout for each payment. Only the transfer is made for many |
| 2 | A day ends at midnight in Tokyo and is paid at 9:00 on the next banking day. The days of a holiday are paid together |
| 3 | The holidays are those of the banks in Korea, because the currency is KRW |
| 4 | A refused batch goes into the next one after the merchant registered another account, in 0.23.0 |
| 5 | A batch with an unknown result holds back the next transfer of that merchant only |
| 6 | A merchant has one limit, the largest batch. All merchants together have two, the amount of a round and the unresolved amount. The figures are approved apart |

No figure above zero is approved, and neither is turning the sender on. Each is asked on its own.

Later on 2026-12-28 the owner approved these three as well:

| # | Approved |
| --- | --- |
| 7 | A batch above the largest amount is not split. It waits, with its reason and the time it began to wait, until people raise the limit |
| 8 | The largest batch has one default for every merchant, and a merchant with a value of its own uses that. Two people approve the default and each value. No figure is approved |
| 9 | Without a list of the holidays only the transfers wait, and the service starts. After a refusal for another reason than the account, the payments go into the batch of the next banking day without another account. When a merchant owes more than what its batch would send, no batch is made and it waits |

**The batch.** The ledger makes it from its own rows, in one transaction under a lock of the merchant. It takes every payout that was recorded for a batch and is in no batch that is open or moved, adds the amounts, and stores the batch with its payments. The caller names a merchant and the day of the payout, and no payment and no amount. The same day asked again gets the batch it got before.

**The rules.**

- A merchant has one open batch at most. A batch is open until the bank proved that it moved the money or never will. Time, silence and a missing record prove nothing.
- A batch has one key, and the rule of 0272 holds for it: an open reservation is granted again, and the key is sent only in the transaction that found no record of the bank for it. A refused batch never gets a second key. Its payments get into another batch, which has its own.
- A batch that moved writes the confirmation of every payment in one transaction, or none.
- A batch that came back stays a batch that moved. Its payments are in no later one, and a person sees it.
- A refusal for the account keeps the merchant without a batch until another account is registered. banking-service tells the ledger whether the account was the reason.
- A payout of the old sender is in no batch. The ledger marks a payout that was recorded for a batch, and a row without the mark, which is every row 0.22.0 writes, is left out.
- A batch above the largest amount is not made and not split. The reason and the time it began to wait are kept and shown.

This replaces:

| Record | What no longer holds |
| --- | --- |
| [0272](0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md) | "One payment goes to the bank under one key, `settlement-<id>`": the key belongs to a batch. D3: a refused payout is paid again in 0.23.0, by the next batch, and no new key for one payout is designed for 0.24.0. D1, D2, D4, D5 and the rule of the open reservation stand, with the batch in the place of the payment |
| [0244](0244-two-logins-for-a-payout-limit.md) | The shape of the limits: a count and an amount for the round and for what is unresolved, for all merchants and for each. The two logins, the stop and the receipt stand |
| [0278](0278-banking-service-chooses-the-account-of-a-payout.md) | "A payment still has at most one attempt": a batch has at most one. How the account is chosen stands |
| [0284](0284-the-ledger-closes-a-reservation-on-a-proven-refusal-and-records-how-it-closed.md) | That the money of a refused payout waits for a new key in 0.24.0. The proof and the two outcomes stand, for a batch |
| [0286](0286-payment-service-reads-that-the-ledger-closed-a-payout-and-takes-it-to-no-sender.md) | That a closed payout has no next step in 0.23.0. That payment-service sends it no other way stands |

money-service records a payout for a batch, makes the batch and grants it, behind `MONEY_PAYOUT_DISPATCH_GRANTS`, and banking-service sends a granted batch, behind `BANKING_PREPARE_PAYOUTS` and `BANKING_SIMULATE_PAYOUTS`. All are off. payment-service does not ask for a batch yet. money-service takes the evidence of banking-service, one row of `payout_batch_evidence` for each kind. Evidence that contradicts what the ledger holds is kept as a hold with its reason and time. It changes no entry, counts the batch as unresolved again and keeps its merchant without a batch and a grant. The [`PayoutBatch`](../models/settlement-gate/README.md) model came first. It holds the rules and twelve weaker ones, eight of which pay a payment twice.

## How large a batch may be

A batch has at most 10,000 payments, `MOST_PAYMENTS_OF_A_BATCH`. This is a technical bound and no limit on money. A merchant with more gets no batch and waits as `TOO_MANY_PAYMENTS`. Measured on 2026-12-29 with `the_steps_of_a_large_batch_are_timed_beside_refunds_payouts_and_other_merchants` and `a_large_batch_and_its_return_are_matched_within_a_step_and_are_timed`, a debug build and PostgreSQL 18 in a container on one developer machine, at least two runs of each size and the slowest one here:

| Payments | Make | Grant | Confirm | Return | Match, all looks | Match of the return |
| --- | --- | --- | --- | --- | --- | --- |
| 100 | 11 ms | 14 ms | 35 ms | 24 ms | 0.1 s | 0.1 s |
| 1,000 | 24 ms | 19 ms | 151 ms | 118 ms | 0.4 s | 0.5 s |
| 5,000 | 87 ms | 25 ms | 712 ms | 511 ms | 0.7 s | 0.6 s |
| 10,000 | 173 ms | 34 ms | 1.4 s | 1.1 s | 1.4 s in 2 looks | 1.1 s |
| 50,000 | 740 ms | 112 ms | 7.2 s | 5.3 s | 8.8 s in 6 looks | 6.3 s in 3 looks |

A confirmation of one payment took 7 to 9 ms, so one at a time 10,000 would take about 80 seconds. Beside each step a refund, a new payout and the grant of another merchant were sent one after another. The slowest of them took 0.24 seconds at 10,000 payments and 0.66 at 50,000, and less than 0.05 beside a batch of 1,000 or fewer. That is the slowest of a few dozen requests and no percentile.

The confirmation decides the number. banking-service waits 10 seconds for the answer, and one that never fits is rolled back and sent again without an end. Another request for the merchant waits 2 seconds for its lock. 10,000 leaves seven times the time of the first and stays below the second, and 50,000 leaves less than half as much again. The confirmation reads and writes 1,000 payments at a time in its one transaction, because a whole batch of 10,000 at once took 43 MB of the 64 MB of the container, and now it takes about 4 at every size. An entry is read by the walk of the ledger only after every older transaction ended, so a reader of new entries is late by the length of the confirmation.

## What we gave up

- The entries of the ledger do not get fewer. A large batch writes all its confirmations in one transaction, so a batch has a largest number of payments. A merchant above it waits until a release raises the number.
- A bank that takes a final refusal back can pay twice, because the payments may be in the next batch by then. The model shows it in `batch_refusal_taken_back`. The simulated bank never does.
- Several days can come together after a holiday, an unknown result or a refusal. A largest amount that fits one day may not fit them, and the merchant then waits for a person.
- A refund after the payout was recorded does not change the batch, also when the batch was refused and is made again. The merchant owes it from later sales.
- A hold stops every later batch of its merchant, and nothing lifts it yet.
- The confirmations of a batch are published with one statement that writes `outlast_outbox` directly. The library writes one message for each call and takes a lock for each, and 20,000 such locks do not fit into the lock table of PostgreSQL with its default settings. Each key is new with its entry, so no two transactions publish one.
- A merchant waits up to a day longer for its money, and longer over a holiday.
- The model has one merchant, three batches and no stop. It proves neither the three services together nor the absence of a deadlock.

## When to decide again

- Before a real bank is connected: its contract has to say which refusals are final.
- When a merchant comes near 10,000 payments in one batch, or the confirmation of a batch takes longer than two seconds.
- When merchants wait because a batch is above the largest amount.
- When money that came back has to be paid again without a person.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073), [#961](https://github.com/chrysaor/jaypay-rs/issues/961), [#735](https://github.com/chrysaor/jaypay-rs/issues/735), [#911](https://github.com/chrysaor/jaypay-rs/issues/911)
- [0285](0285-banking-service-delivers-a-proven-refusal-and-records-an-answer-of-the-bank-only-when-it-changes.md), [0290](0290-settlement-reads-the-journal-of-the-ledger-from-its-own-place-to-hear-of-a-return.md)
