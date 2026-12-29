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

After a review of large batches the owner approved these three too:

| # | Approved |
| --- | --- |
| 10 | One transfer a day for a merchant stays, also for a large batch |
| 11 | The records of the payments are written in parts, after the entry of the bank |
| 12 | The next transfer of a merchant waits until the records of the last one are done |

**The batch.** The ledger makes it from its own rows, in one transaction under a lock of the merchant. It takes every payout that was recorded for a batch and is in no batch that is open or moved, adds the amounts, and stores the batch with its payments. The caller names a merchant and the day of the payout, and no payment and no amount. The same day asked again gets the batch it got before.

**The rules.**

- A merchant has one open batch at most. A batch is open until the bank proved that it moved the money or never will. Time, silence and a missing record prove nothing.
- A batch has one key, and the rule of 0272 holds for it: an open reservation is granted again, and the key is sent only in the transaction that found no record of the bank for it. A refused batch never gets a second key. Its payments get into another batch, which has its own.
- The evidence of the bank is taken in one short transaction whatever the size of the batch: the evidence, one entry between the bank and the clearing account of the batch, the end of the batch, the unresolved amount and the work that is left. A job then confirms, reverses or releases up to 1,000 payments in a transaction, each against the clearing account of the batch.
- The work is done when every payment was looked at by its number and their count and sum are those of the batch. A balance of zero does not say so: a batch that came back before its first confirmation has one. An entry that is there already is passed only when it and its command are exactly the expected ones, and any other stops the work and holds the batch.
- A return waits for no confirmation to be booked, and its reversals begin when all confirmations are there. So it ends whether it comes before, between or after them.
- A hold stops decisions, not facts. A movement and a return that the bank proves are booked on a held batch, a claim that is not proven makes no entry, and the batch stays held.
- Until the work of a batch is done, the release after a refusal as well, its merchant gets no other batch and no first grant, and the answer names the batch.
- A batch that came back stays a batch that moved. Its payments are in no later one, and a person sees it.
- A refusal for the account keeps the merchant without a batch until another account is registered. banking-service tells the ledger whether the account was the reason.
- A payout of the old sender is in no batch. The ledger marks a payout that was recorded for a batch, and a row without the mark, which is every row 0.22.0 writes, is left out.
- The entry of a movement and the entry of its return are each matched with one line of the statement of the bank, by the number, the request and the amount the bank proved. The payments of the batch have no line of the bank. A return names its own request, because the bank books it under a request of its own.
- Money that a batch moved or got back counts as a payout in the balances, the kept sums and the full recount. The payments of a batch count as under way only until the entry of its movement, and not until each is confirmed. Otherwise the part that is still unconfirmed would explain away another difference of up to its amount. A comparison of an earlier moment uses only the entries of before that moment.
- A batch takes 10,000 payments at most. A merchant with more waits as `TOO_MANY_PAYMENTS`. The number bounds the one transaction that makes the batch. It is a technical bound of the implementer and not one of the figures the owner approves, and making a batch in parts is left for a later step.
- A batch above the largest amount is not made and not split. The reason and the time it began to wait are kept and shown.

This replaces:

| Record | What no longer holds |
| --- | --- |
| [0272](0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md) | "One payment goes to the bank under one key, `settlement-<id>`": the key belongs to a batch. D3: a refused payout is paid again in 0.23.0, by the next batch, and no new key for one payout is designed for 0.24.0. D1, D2, D4, D5 and the rule of the open reservation stand, with the batch in the place of the payment |
| [0244](0244-two-logins-for-a-payout-limit.md) | The shape of the limits: a count and an amount for the round and for what is unresolved, for all merchants and for each. The two logins, the stop and the receipt stand |
| [0278](0278-banking-service-chooses-the-account-of-a-payout.md) | "A payment still has at most one attempt": a batch has at most one. How the account is chosen stands |
| [0284](0284-the-ledger-closes-a-reservation-on-a-proven-refusal-and-records-how-it-closed.md) | That the money of a refused payout waits for a new key in 0.24.0. The proof and the two outcomes stand, for a batch |
| [0286](0286-payment-service-reads-that-the-ledger-closed-a-payout-and-takes-it-to-no-sender.md) | That a closed payout has no next step in 0.23.0. That payment-service sends it no other way stands |

money-service records a payout for a batch, makes the batch and grants it, behind `MONEY_PAYOUT_DISPATCH_GRANTS`, and banking-service sends a granted batch, behind `BANKING_PREPARE_PAYOUTS` and `BANKING_SIMULATE_PAYOUTS`. All are off. payment-service asks for the batches in a scheduled job, behind `PAYMENT_PREPARE_PAYOUTS`, which is off too. It records the payouts, links the payments and settles them in steps of a fixed size, and each step keeps where the next one begins. A payment settles only while the ledger says that its batch moved, that every payment of it is confirmed, and that it is neither held nor returned. The implementer chose to read the batch again before each page and not once in a run: that is one read for every 1,000 payments, 10 reads and 29 ms of the 3.7 seconds that 10,000 payments took on a developer machine, and it leaves at most one page to a return that comes in between instead of the whole rest of the batch. A lock over both databases, which alone would leave none, was not taken. The payments a return or a hold left unsettled stay paid, are in no later batch, and the batch is read again in every run. The sender of single payouts that 0.22.0 has behind the same switch was never on and is gone. money-service takes the evidence of banking-service, one row of `payout_batch_evidence` for each kind. Evidence that contradicts what the ledger holds is kept as a hold with its reason and time. It counts the batch as unresolved again and keeps its merchant without a batch and a grant. The [`PayoutBatch`](../models/settlement-gate/README.md) model came first. It holds the rules and sixteen weaker ones, eight of which pay a payment twice.

## What we gave up

- The entries of the ledger get more, not fewer: one or two for the batch beside those of its payments. Between the evidence and the last part the clearing account of the batch holds the rest, and a reader of one payment sees it unconfirmed although the money moved. With 10,000 payments, three runs each took 0.18 to 0.19 seconds to make the batch, 0.03 to 0.04 to grant it, 0.01 to 0.02 to take a movement or a return, 10.3 to 11.0 for the job to confirm all payments or to reverse them, 0.10 to 0.11 to compare the balances and 0.30 to 0.33 to match the statement. That was against a PostgreSQL of the tests on a shared machine and with a nearly empty ledger, so it says nothing of AWS or of a full table. The job starts once a minute, which comes on top. A part of 1,000 took about 1.1 seconds. A third of that or less was needed with one statement that writes `outlast_outbox` beside the library, and a part is short enough without that exception.
- The process of the job takes the last four connections PostgreSQL has while a rollout runs.
- A bank that takes a final refusal back can pay twice, because the payments may be in the next batch by then. The model shows it in `batch_refusal_taken_back`. The simulated bank never does.
- Several days can come together after a holiday, an unknown result or a refusal. A largest amount that fits one day may not fit them, and the merchant then waits for a person.
- A refund after the payout was recorded does not change the batch, also when the batch was refused and is made again. The merchant owes it from later sales.
- A merchant with more than 10,000 payments ready gets no batch at all, and its number only grows. Nothing ends that yet.
- A return that the bank booked before the end of a day and the ledger took after it shows as a difference of that day. The ledger does not know when the bank booked it, and explaining the day with a later entry would give another answer for the same moment.
- A hold stops every later batch of its merchant, and nothing lifts it yet.
- A merchant waits up to a day longer for its money, and longer over a holiday.
- While a batch settles, some of its payments are settled and the others still paid, because they are settled in steps and not in one transaction. When it is returned in the middle, they stay so.
- A merchant is paid after the ones before it in the same run. One with many payments makes the others wait.
- The model has one merchant, three batches and no stop. It proves neither the three services together nor the absence of a deadlock.

## When to decide again

- Before a real bank is connected: its contract has to say which refusals are final.
- When the work on a large batch keeps its merchant from the batch of the next day.
- When merchants wait because a batch is above the largest amount, or before a merchant with more than 10,000 payments a day is taken.
- When money that came back has to be paid again without a person.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073), [#961](https://github.com/chrysaor/jaypay-rs/issues/961), [#735](https://github.com/chrysaor/jaypay-rs/issues/735), [#911](https://github.com/chrysaor/jaypay-rs/issues/911)
- [0285](0285-banking-service-delivers-a-proven-refusal-and-records-an-answer-of-the-bank-only-when-it-changes.md), [0290](0290-settlement-reads-the-journal-of-the-ledger-from-its-own-place-to-hear-of-a-return.md)
