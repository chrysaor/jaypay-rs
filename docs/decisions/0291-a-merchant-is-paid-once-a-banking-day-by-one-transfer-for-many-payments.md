# 0291. A merchant is paid once a banking day by one transfer for many payments

## Release

0.23.0 (unreleased)

## Status

accepted, "registered after the return" and an account compared by its registration superseded by [0296](0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md), the switches that keep the batches off superseded by [0323](0323-the-sender-of-one-payout-for-each-payment-is-deleted.md) and [0325](0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md)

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

The owner also decided that no request does long work.

**The batch.** The ledger makes it from its own rows. The caller names a merchant and the day of the payout, and no payment and no amount.

1. The request closes the target in a short transaction under a lock of the merchant: every payout that was recorded for a batch and is in no batch that is open or moved. It keeps the place of the last one, the count and the sum in a draft. A payout recorded later waits for the next payout day.
2. A job puts the payments into the draft, up to 1,000 in a transaction, and checks each against its obligation, its entries and its command.
3. When all are in, a short transaction compares the count and the sum, judges again everything that can keep a merchant without a batch, and makes the batch. If something changed, it drops the draft instead, and the job releases its payments before another target is closed.

A draft is no batch: nothing is granted or sent for it. The same day asked again gets the state of the draft and then the batch.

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
- payment-service records many payouts of one merchant in one request and one transaction, and each payment gets its own answer. A refusal of one keeps no other from being recorded, so a stale quote does not hold up a day. There is no route for one payment of a batch. A request holds the lock of its merchant until it commits, so its size is bounded by what that costs the others. On the machine of the tests 10,000 payouts took 120 seconds one at a time, 17 with ten in a request, and 10.6 with a hundred, whose longest request took 0.13. A thousand in a request saved about a tenth more and held the merchant for about a second, so 100 is the most.
- The place of a payout is a number taken under a lock that the recording and the closing of a target share, and not its payment number. A payment with a lower number can be recorded later. The lock is not the one of the merchant, because the grant holds that one while it waits for the usage row, and no recording may wait for that.
- The job that posts the payments makes the batches too. A merchant gets no target while its last work is open, so the two never compete for one merchant, and one place in the queue lets them take turns. A pause of the job stops both. The stop of the payouts stops only new batches.
- A draft whose payment, count or sum is not as recorded is not dropped. It stops, and its merchant waits as `DRAFT_STOPPED`, because the next draft would meet the same payment.
- A stopped draft and stopped work are checked again when one operator asks for it with a reason. The person decides nothing about the money: the job looks at every payment from the first one, counts anew and compares what is written instead of writing it again. No action leaves a payment out.
- The hold that a stop made ends in the transaction that finishes the check, and no other hold does. The batch stays held until then, so nothing is settled or sent on the word of a check that has not ended. The row of the hold stays with its end and the check that ended it.
- A hold for a stop gives way to what the bank says. While there was one hold for a batch and it never ended, a contradiction of the bank could be passed over on a held batch. Since this hold can end, such a contradiction takes its place under its own reason.
- A hold for what the bank said ends when one staff member asks and another approves. The owner decided that this takes two people whatever the amount of the batch. It uses the approvals money-service has, with the action `PAYOUT_HOLD_RELEASE`, and no new approval scheme.
- No person writes a fact of the bank. The ledger itself checks at the request and again in the transaction of the approval: the outcome is proven, a movement and a return each agree with one line of a statement that the bank did not change or withdraw afterwards, a refused or cancelled batch is named by no line under any request id, and no record of the payments is stopped. A release that could be approved on the state of the request alone would let a contradiction that came between the two people pass.
- A statement that has not come cannot say that no money moved. For a refused or cancelled batch the ledger therefore needs the newest statement of every day from the day of the grant through the second banking day after the later of the grant and the last hold. The implementation chose this bound. It is the number the owner set for a transfer that is not proven, which guards against the same risk of paying twice, and the owner did not set it for a release. A year whose bank holidays are not listed gives no such day, and the batch stays held. The days the banks are open moved from payment-service to `jaypay-business-zone`, because the ledger and payment-service now both count them and one list must not be copied.
- A batch is not released while money the bank sent back is not booked as one return of the whole amount, or while more came back than that return. banking-service says with each hold it sends what its records show of money sent back, as one value and not as the cause of the hold, because a batch held for another cause first keeps that cause: nothing, money that the one return it told or will tell accounts for, or money beyond that return. It works the value out from the records of the bank and the number of the return it queued, and not from whether the ledger acknowledged the return, because a lost answer would change it and hold a released batch again without a reason. The value is part of what makes a hold a new one, so a change of it alone sends a hold with the next number. The ledger keeps it with the hold and judges by the last hold of banking-service: with money that awaits its return it refuses the release until the return is booked, and with money beyond the return it refuses whatever is booked. One value was chosen over a flag that a booked return cancels: with the flag a return that the ledger booked first hid money that came back a second time, and a return that the bank proved and the ledger refused was not a warning at all. The verdict is the same whichever of the hold and the return reaches the ledger first. A release would otherwise settle the batch as paid in full while money of it is back at JayPay.
- The holds of a batch are numbered in both services, and the approval keeps the last number it had seen. A hold with a higher number overtakes the approval. After a release, a contradiction is a new hold with the next number: the ledger does not hold a batch again for the evidence it released, and banking-service does not queue a hold for the state of the records of the bank that its last hold already told, so the proof that is sent again every 30 seconds does not undo the release, and anything that differs does.
- A release sends nothing and writes no entry. It takes the amount from what is unresolved and lets payment-service settle what is left, and the merchant is paid by the ordinary batch of the next payout day.
- banking-service is not told of a release. Its rows are what the bank said and when, and a release decides nothing about them.
- A transfer whose outcome the bank never proves is closed as cancelled, and its payments go into the next batch. The owner decided that this takes four things: the bank was asked to cancel under the same request id and answered for certain that it cancelled or does not pay, where no answer and a request the bank does not know are not enough. Every statement from the last attempt to send through the second banking day after it is there and has no line of the request. The request id can never be sent again. One person asks and another approves, whatever the amount. Until then the batch waits, and the page says for what and until which day.
- The batch flow never asked the bank to cancel, so an action for it is new: an operator asks, with a reason, on the Payout batches page, and banking-service asks the bank, records the answer, keeps the request and queues a hold in one transaction under the lock of the key. The implementation chose this shape. A cancel that is asked always holds the batch, because a hold keeps a refusal and a cancellation from the ledger: after a person stepped in, the batch ends by a movement the bank proves or by two people, and never by the path that needs neither a second person nor the statements. A second request is a second row and leaves one hold. A batch of which nothing shows that it reached the bank takes no cancel, since it can still be sent and a cancel of its key would end it a second way.
- banking-service decides whether the cancel is confirmed, from the answer and the records of the bank, and tells the ledger the bank number with the hold. It takes the confirmation back with the next hold when the records change. The implementation reads the owner's words strictly here: only a record of this very transfer that did not move confirms, and the answer of the bank to a cancel of a key it never received does not, although the simulated bank then refuses the key for good. The ledger reads the confirmation from the hold of banking-service with the highest number, so neither the order in which holds arrive nor a repeat changes what it decides, and it refuses while one of its own open holds says that money moved or came back.
- No separate lock on the request id was added. The ledger grants a held or a closed batch for an inquiry only, and banking-service sends a key only while nothing shows that it reached the bank, a fact that never turns back. Both held before, and tests of the close assert them.
- The close is the release of the holds with one more effect, not a second action: the same request, the same approval `PAYOUT_HOLD_RELEASE`, the same checks of the statements with the number of the cancel as the bank number, and in the transaction of the approval the ledger takes a cancellation through the code that takes one from banking-service. So the batch, the usage, the release of its payments and the wait of its merchant cannot end differently from a cancelled batch. The window of the statements is the one of a release, from the grant through the second banking day after the later of the grant and the last hold. It is not shorter than the one the owner set, because the hold of the cancel comes after the last attempt to send.
- A batch takes 10,000 payments at most. A merchant with more waits as `TOO_MANY_PAYMENTS`. No transaction needs this number since a batch is made in parts. It stays until a larger batch was measured. It is a technical bound of the implementer and not one of the figures the owner approves.
- A batch above the largest amount is not made and not split. The reason and the time it began to wait are kept and shown.

This replaces:

| Record | What no longer holds |
| --- | --- |
| [0272](0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md) | "One payment goes to the bank under one key, `settlement-<id>`": the key belongs to a batch. D3: a refused payout is paid again in 0.23.0, by the next batch, and no new key for one payout is designed for 0.24.0. D1, D2, D4, D5 and the rule of the open reservation stand, with the batch in the place of the payment |
| [0244](0244-two-logins-for-a-payout-limit.md) | The shape of the limits: a count and an amount for the round and for what is unresolved, for all merchants and for each. The two logins, the stop and the receipt stand |
| [0278](0278-banking-service-chooses-the-account-of-a-payout.md) | "A payment still has at most one attempt": a batch has at most one. How the account is chosen stands |
| [0284](0284-the-ledger-closes-a-reservation-on-a-proven-refusal-and-records-how-it-closed.md) | That the money of a refused payout waits for a new key in 0.24.0. The proof and the two outcomes stand, for a batch |
| [0286](0286-payment-service-reads-that-the-ledger-closed-a-payout-and-takes-it-to-no-sender.md) | That a closed payout has no next step in 0.23.0. That payment-service sends it no other way stands |

money-service records a payout for a batch, makes the batch and grants it, behind `MONEY_PAYOUT_DISPATCH_GRANTS`, and banking-service sends a granted batch, behind `BANKING_PREPARE_PAYOUTS` and `BANKING_SIMULATE_PAYOUTS`. All are off. payment-service asks for the batches in a scheduled job, behind `PAYMENT_PREPARE_PAYOUTS`, which is off too. It records the payouts, links the payments and settles them in steps of a fixed size, and each step keeps where the next one begins. A payment settles only while the ledger says that its batch moved, that every payment of it is confirmed, and that it is neither held nor returned. The implementer chose to read the batch again before each page and not once in a run: that is one read for every 1,000 payments, 10 reads and 29 ms of the 3.7 seconds that 10,000 payments took on a developer machine, and it leaves at most one page to a return that comes in between instead of the whole rest of the batch. A lock over both databases, which alone would leave none, was not taken. The payments a return or a hold left unsettled stay paid, are in no later batch, and the batch is read again in every run. The sender of single payouts that 0.22.0 has behind the same switch was never on and is gone. money-service takes the evidence of banking-service, one row of `payout_batch_evidence` for each kind. Evidence that contradicts what the ledger holds is kept as a hold with its reason and time. It counts the batch as unresolved again and keeps its merchant without a batch and a grant. The [`PayoutBatch`](../models/settlement-gate/README.md) model came first. It holds the rules and the weaker ones that break them.

## What we gave up

- The entries of the ledger get more, not fewer: one or two for the batch beside those of its payments. Between the evidence and the last part the clearing account of the batch holds the rest, and a reader of one payment sees it unconfirmed although the money moved. With 10,000 payments, three runs each took 0.04 seconds to close the target, 0.86 to 0.92 for the job to fill the draft and make the batch, 0.03 to 0.05 to grant it, 0.01 to 0.02 to take a movement or a return and 9.0 to 14.2 for the job to confirm all payments or to reverse them. Three earlier runs took 0.10 to 0.11 to compare the balances and 0.30 to 0.33 to match the statement. That was against a PostgreSQL of the tests on a shared machine and with a nearly empty ledger, so it says nothing of AWS or of a full table. The job starts once a minute, which comes on top. A part of 1,000 took about 1.1 seconds. A third of that or less was needed with one statement that writes `outlast_outbox` beside the library, and a part is short enough without that exception.
- A batch leaves about five minutes after the run that asked for it, because payment-service passes over a batch that is being made and asks again in its next run. In one real run for four merchants with 3,540 payments the ledger made the batches 5 to 61 seconds after the run began, and all left 303 seconds after it began. To ask once more at the end of the run was compared and not taken: the job of the ledger starts once a minute, so only one of the four batches was made when that run ended after 43 seconds. It would have left sooner by over four minutes, for one more request for each merchant and a second way to send. The payout is due on the day and not at a minute.
- The process of the job takes the last four connections PostgreSQL has while a rollout runs.
- A bank that takes a final refusal back can pay twice, because the payments may be in the next batch by then. The model shows it in `batch_refusal_taken_back`. The simulated bank never does.
- Several days can come together after a holiday, an unknown result or a refusal. A largest amount that fits one day may not fit them, and the merchant then waits for a person.
- A refund after the payout was recorded does not change the batch, also when the batch was refused and is made again. The merchant owes it from later sales.
- A merchant with more than 10,000 payments ready gets no batch at all, and its number only grows. Nothing ends that yet.
- A return that the bank booked before the end of a day and the ledger took after it shows as a difference of that day. The ledger does not know when the bank booked it, and explaining the day with a later entry would give another answer for the same moment.
- A hold for what the bank said keeps its merchant without a later batch until two people release it. A batch whose outcome the bank never proves waits until the bank confirms a cancel, and one the bank says it never received waits until the bank shows a record. A batch that was closed as cancelled and whose transfer arrives all the same can be paid twice, like a refused one: the confirmed cancel, the statements and the hold that follows are the guards, and none of them takes the money back. A hold of banking-service that takes a confirmation back can reach the ledger after the approval, because the two services share no transaction. A batch that the bank refused, that was released and that moved all the same can be paid twice, because its payments may be in the next batch by then: the statements through the second banking day after its last hold are the only guard. A batch of which a part came back, or of which money came back again after its return, is released by nothing, because the ledger books only one return of the whole amount and no action books a part or a second return. A stop does so until its cause is put right and a check passes, and no action puts the cause right.
- A check looks at every payment again and not only at those after the stop. For 10,000 payments that is ten parts of the job, during which the list of the payments shows them as not confirmed yet.
- A batch is made up to a minute after it was asked for, because the job starts once a minute, and the caller has to ask again.
- A draft that is dropped was filled for nothing, and emptying it takes parts of the job as well.
- A merchant waits up to a day longer for its money, and longer over a holiday.
- While a batch settles, some of its payments are settled and the others still paid, because they are settled in steps and not in one transaction. When it is returned in the middle, they stay so.
- A merchant is paid after the ones before it in the same run. One with many payments makes the others wait.
- The model has one merchant, three batches and no stop. It proves neither the three services together nor the absence of a deadlock.

## When to decide again

- Before a real bank is connected: its contract has to say which refusals are final.
- When the work on a large batch keeps its merchant from the batch of the next day.
- When merchants wait because a batch is above the largest amount, or before a merchant with more than 10,000 payments a day is taken.
- When money that came back has to be paid again without a person. Decided on 2026-12-29, see the addition below.

## Addition of 2026-12-29: money that came back leaves again

The owner approved that money the bank returned goes into the next batch by itself, without the approval of a person, once all three hold: one line of a bank statement agrees with the return, every payment of the batch is taken back and no hold is open, and the merchant registered another account after the return that the bank confirmed. [The states](../flow-states.md#money-that-came-back-leaves-again) say where each is read.

The rest are choices of the implementation and can be changed without the owner:

- The same rule as after a refusal for the account decides it, in the same code: the request that closes a target, the end of the draft and the grant each read the three conditions, so a line the bank changes after the draft opened drops the draft, and one it changes after the batch was made keeps the grant back. A grant asked again for a batch that has its reservation reads the line and the account again as well, and answers that the bank may only be asked, because the transfer may have left.
- While a condition does not hold, the payments of the merchant that were never sent wait too. Before this addition they went to the same account the day after a return.
- "After the return" compares the time the ledger recorded the return with the time banking-service wrote the change of the account, each by the clock of its own database. Another account that was registered before the return does not count, and the same account registered again is no change at all.
- A second transfer of a payment has its own keys, `confirmed:payout:<id>:batch:<batchId>` and `returned:payout:<id>:batch:<batchId>`, so the first transfer, the return and the second transfer all stay in the journal. One new reason a merchant waits, `RETURN_NOT_ON_THE_STATEMENT`, and no new alert.
- The payment stays `SETTLED` in payment-service and no second settlement event is published. The check of the payments against the ledger compares how often each side saw the payment come back.

What it leaves open:

- A part of the amount that comes back, and a second return of the same transfer, hold the batch as before.
- An account is compared by its registration, and banking-service gives the same bank account a new registration when it is registered again after another one. So the account the money came back from can count as another account, [#1160](https://github.com/chrysaor/jaypay-rs/issues/1160).
- The two times of "after the return" are of two databases, and the time of a change is the start of its transaction. #1160 replaces the comparison.
- A return the ledger records before payment-service heard of it can be asked for a later batch first. payment-service then cannot link the payments and asks again in the next run.
- When the two sides do not agree on how often a payment came back, the check reads it as under way and not as a finding.
- The model `batch_refusal_taken_back` was not extended to a return, and no model covers the second transfer.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073), [#961](https://github.com/chrysaor/jaypay-rs/issues/961), [#735](https://github.com/chrysaor/jaypay-rs/issues/735), [#911](https://github.com/chrysaor/jaypay-rs/issues/911)
- [0285](0285-banking-service-delivers-a-proven-refusal-and-records-an-answer-of-the-bank-only-when-it-changes.md), [0290](0290-settlement-reads-the-journal-of-the-ledger-from-its-own-place-to-hear-of-a-return.md)
