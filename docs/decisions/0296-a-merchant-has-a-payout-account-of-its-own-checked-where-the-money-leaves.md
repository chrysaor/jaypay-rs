# 0296. A merchant has a payout account of its own, checked where the money leaves

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

A merchant may change its bank account while payments wait to be paid. [0278](0278-banking-service-chooses-the-account-of-a-payout.md) binds an attempt to the account that is current when it is recorded and never compares it again, so a batch that waits for a limit is sent to the account of before. A stolen login can change the account, and the next payout goes to the thief. The account a member tops up from is also the one a merchant is paid to. A merchant that goes back to an account gets another registration id for it, and the ledger, which compares ids, reads it as another account.

Two outside reviews compared the designs with the code. The second found that 0.22.0 reads the greatest registration id of a member as its current account, and later releases the last row of `bank_account_change`. An early form of this change used the id of an earlier registration again. Beside 0.22.0, or after a rollback to it, a member that went back from C to A would have been debited at C by a top-up. A run of both reads on PostgreSQL 18 showed it.

## Options

For a change while payments wait:

1. Refuse it.
2. Take it and pay the new account at once.
3. Take it, wait before the new account is paid, and check the account again at the moment the money leaves.

For who decides a change: a second person of the staff, or the merchant with a confirmed account and holder.

For the identity of an account: use a registration id again once no instance of 0.22.0 is left, or keep payout accounts in a table of their own.

## Decision

Option 3, by the merchant, in a table of its own. On 2026-12-30 the owner approved these:

| # | Approved |
| --- | --- |
| 1 | The payout account is separate from the funding account, and the merchant changes it itself, also while payments wait to be paid. No staff approval |
| 2 | After every designation the merchant waits until 09:00 in Tokyo on the second Korean banking day after it. The first designation waits too |
| 3 | An attempt of an earlier designation, or of a payout day that is over, that the bank has not seen is closed, in the place of the sentence of 0278 that an attempt keeps its account whatever comes. Its payments go into the next batch |
| 4 | Money that came back leaves again when the payout account is another real account than the one it went to, once the check where the money leaves is in place. This takes the place of "registered after the return" of [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) |
| 5 | The holder is compared before an account is designated, so [#1087](https://github.com/chrysaor/jaypay-rs/issues/1087) comes first |
| 6 | The gateway gets the routes for the merchant and a read for the staff. They open in the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) that ends the sender of single payments |
| 7 | A second proof of identity, a notice that is sent and a freeze are there before a real bank is connected |

A table of its own needs no order between a rollout and a write: 0.22.0 never reads a payout account, so it cannot take one for the funding account. The other way is safe only while everybody keeps the order, also at a rollback.

The rest are choices of the implementation and can be changed without the owner. They are added to here as each part is built.

**The funding account stays as 0.22.0 reads it.** Each registration of another account than the current one is a new row, also for an account of before. Under the lock of the member its id is greater than every id the member has: when the block of ids of the instance is behind, the next value of the sequence is taken on the same connection. So the greatest id and the last change name one account, whichever instance of this release registered it.

**The change a request saw.** A request for another account sends `expectedChangeId`, the number of the last row of `bank_account_change` it saw. Equal to the last row, it changes the account. When it names the current account, it is answered that account whatever it saw, which ends a repeat after a lost answer or a 503. Otherwise it is refused with 409 `BANK_ACCOUNT_CHANGED` and the account of now. A request without the field is one that saw no change. Every caller in the repository that sends none registers a first account, and a second way in for callers of before would be a way around the check.

**The same number written in another way.** Account numbers of digits, `-` and spaces are compared by their digits, zeros at the front included. A number with another character is compared as it is written, because the simulated bank decides by the ending of a number, such as `-refused`, and `100-1-refused` must not become the account `1001-refused`. What is stored and sent to the bank is what the member wrote, without the spaces around it.

**The time of a change.** The registration sets `READ COMMITTED` itself, so what it reads after the lock is what the request before it committed, and writes `changed_at` from `clock_timestamp()` after the lock.

**The payout account.** `merchant_bank_account` has one row for one bank code and account number of a merchant, kept by a unique constraint, and `payout_designation` one row for each revision. No row is changed. The id of an account comes from the sequence of the registrations, so no id names a payout account here and a registration in what the ledger recorded before. The registrations take their ids from it in blocks. The first block of a new database was read in two steps and could cover an id taken between them, so it now holds the id 1 alone. A designation keeps the business number the bank confirmed as the holder. A change is compared with that number, so no request states its own holder and banking-service asks no other service. The column cannot be empty, so there is no designation whose holder was not compared.

**The first designation.** payment-service names the registration it checked at the admission, by its id. It does not read the current account again, which can be another by then, and it copies no account number. The row is written in the transaction of the admission and a scheduled job hands it over until banking-service designates or refuses it. It is written only while the switch is on. Rows collected before the cutover would name the account of the admission for a merchant that is paid to a later one. A bank name that is not known to mean one bank is refused and not guessed.

**The merchants of before.** A preview asks banking-service about each admitted merchant and counts the answers by reason. It runs the checks of the designation itself, so the two cannot disagree on an account that did not change between them. A page without every answer counts nobody.

**A batch that never left.** A batch whose account or day is over has to end, or its merchant gets no other. A refusal and a cancellation are words of the bank and carry its number, and a batch that never went there has none. So there is a fourth outcome, `NOT_SENT`, that banking-service says from its own records. Its row in `payout_batch_delivery` is the proof, the queue and the bar at once: no request sends a batch that has one, however late its grant arrives. The ledger takes it before and after a grant, gives the unresolved amount back once, and frees the payments for the next batch. When the bank says anything of the batch later, it is held for a person. Silence and time prove nothing, so a batch the bank may have received is never closed this way.

**The check where the money leaves.** The transfer is written in the transaction that holds the locks of the key and of the merchant, and a change of the account takes the lock of the merchant too. So a change is before the transfer or after it, never beside it. What decides about leaving takes the merchant first and the attempt second. The job that tells the ledger decides nothing about it, holds the attempt alone and never waits for the merchant. The check looks at the revision first, at the day next and at the wait last. The other order would leave a batch open whose day passes while its account still waits. It compares the revision and not the account: a merchant that changed and came back starts a new wait, and a batch of before does not use the old one. The same check runs before the ledger is asked, so a batch that waits or is over takes no room in a limit. payment-service sends the day of the batch, the attempt keeps it and the ledger compares it, because a day that was assumed to be today could send an old batch. A request without a day is refused. While an account waits, a batch is still made each payout day and closed at the first look after it. It holds nothing, and its payments go into the next one.

**Money that came back.** The ledger compares the account and no longer the time it was designated, so `accountCurrentSince` left its requests, `account_current_since` its draft and `currentSince` the answer for the funding account. An account chosen before the return now counts. The id of an account is the same whenever the merchant comes back to it, so the money does not go back to where it came from, also not after a second return from another account. The time was there because a registration got a new id each time and nothing looked at the account where the money leaves. Neither holds any more.

**Closed until the cutover.** The routes exist only with `BANKING_PAYOUT_ACCOUNTS`, and a change needs a gateway that proved its name, which the default Compose does not have. `BANKING_PREPARE_PAYOUTS` needs `BANKING_PAYOUT_ACCOUNTS`, because a batch goes to nothing else.

## What we gave up

- Until the payout account is built, a merchant that goes back to an account has another id for it, as before. The sender of batches is off.
- An account can be stored twice, once to top up from and once to be paid to. They are two choices of the member and are not kept equal.
- An instance of 0.22.0 can still give a later registration a smaller id than one before it. Only an instance of this release takes care of it.
- Bank names are compared as they are written until a list of banks takes their place.
- The customer site of 0.22.0 cannot replace an account beside a banking-service of this release, until the page is loaded again.
- The first payout of a new merchant leaves a banking day later than without the wait, and later still when its designation is late.

## When to decide again

- Before a real bank is connected: the second proof of identity, the notice that is sent, the freeze and the protocol of the call to the bank.
- When the cutover does not fit in 0.23.0. The parts before it stay closed until then.
- With each later part of [#1160](https://github.com/chrysaor/jaypay-rs/issues/1160).

## Links

- [#1160](https://github.com/chrysaor/jaypay-rs/issues/1160), [#1087](https://github.com/chrysaor/jaypay-rs/issues/1087), [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [0278](0278-banking-service-chooses-the-account-of-a-payout.md), [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md)
