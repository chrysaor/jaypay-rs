# 0296. A change of the payout account is checked where the money leaves

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

A merchant may change its bank account while payments wait to be paid. [0278](0278-banking-service-chooses-the-account-of-a-payout.md) binds an attempt to the account that is current when it is recorded and never compares it again, so a batch that waits for a limit is sent to the account of before. A stolen login can change the account, and the next payout goes to the thief. An outside review compared a first design with the code and found that the check has to be where the record of the bank is written, that one real account had several registrations, that a request whose answer was lost could undo a later change, and that "after the return" was judged by two clocks.

Every registration made a new row of `registered_bank_account`, so a merchant that went back to an account got another id for it, and the ledger, which compares ids, read it as another account.

## Options

1. Refuse a change while payments wait.
2. Take the change and pay the new account at once.
3. Take the change, wait before the new account is paid, and check the account again at the moment the money leaves.

For the identity of an account: a reference of its own that travels to the ledger, or the registration id that is there, made stable. For a repeated request: an operation id stored with each request, or the number of the change the caller saw.

## Decision

Option 3. On 2026-12-30 the owner approved these:

| # | Approved |
| --- | --- |
| 1 | An account may be changed while payments wait to be paid |
| 2 | After a change the merchant waits two banking days before the new account is paid |
| 3 | A change after a refusal or a return waits the same |
| 4 | An attempt to the account of before that the bank has not seen is not sent. It is closed, in the place of the sentence of 0278 that an attempt keeps its account whatever comes |
| 5 | A batch is sent on its own payout day only. One that could not leave is closed and its payments go into the next batch |
| 6 | Money that came back leaves again when the current account is another real account than the one it went to, once the check of 4 is in place. This takes the place of "registered after the return" of [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) |
| 7 | Until the holder of an account can be compared, a change is taken, and that comparison is a condition for turning the new sender on |
| 8 | The notice of a change comes in two steps: on the screen first, and sent to the merchant before a real bank is connected |

The rest are choices of the implementation and can be changed without the owner. They are added to here as each part is built.

**One account, one registration.** Under the lock of the member, a registration of the bank name and the account number of a valid registration the member already has stores no new row: the change record names the earlier registration, the one that was current last when there are several. Account numbers of digits, `-` and spaces are compared by their digits, zeros at the front included. The design said to keep only the digits of every number. A number with another character is compared as it is written instead, because the simulated bank decides by the ending of a number, such as `-refused`, and `100-1-refused` must not become the account `1001-refused`. What is stored and sent to the bank is what the member wrote, without the spaces around it, so no row of before is rewritten and the comparison is one function in the service and not a second copy in SQL. No account number and no new reference goes to the ledger: `accountId` is the reference, and it is stable now.

**A refused account.** With one id for an account, "was this account ever refused for the account" would keep an account out for good. banking-service and the ledger now both ask whether the last batch of the merchant that the bank moved or refused for the account is such a refusal of the current account. banking-service reads it from `payout_batch_delivery`, the rows it queues for the ledger, and the ledger from `payout_batch.closed_as` and `of_the_account`, which those rows set, so the two read one fact. A cancelled batch and a refusal for another reason say nothing of an account and are passed over, so the merchant waits until a batch was paid to another account. A batch that moved and came back counts as moved: the bank took that account then, and the return has its own rule.

**The change a request saw.** A request for another account sends `expectedChangeId`, the number of the last row of `bank_account_change` it saw. Equal to the last row, it changes the account. When it names the current account, it is answered that account whatever it saw, which ends a repeat after a lost answer or a 503. Otherwise it is refused with 409 `BANK_ACCOUNT_CHANGED` and the account of now. The number and not the registration id is compared, because the id is used again. A request without the field is one that saw no change. Every caller in the repository that sends none registers a first account, and a second way in for callers of before would be a way around the check. The customer site of 0.22.0 is refused when it replaces an account, until the page is loaded again.

**The time of a change.** The registration sets `READ COMMITTED` itself, so what it reads after the lock is what the request before it committed, and writes `changed_at` from `clock_timestamp()` after the lock.

## What we gave up

- The bank name is compared as it is written. Two writings of one bank are two registrations until a bank code takes its place.
- Registrations stored twice before this stay as they are, and an attempt to one of them is not read as sent to the other.
- A merchant whose only account was refused and is taken again by the bank registers another account before it is paid by a batch.
- banking-service reads the refusal from its deliveries, which are queued once a statement proves the answer. Between the answer of the bank and that proof the batch is still open in the ledger, which makes no other batch for the merchant.
- The customer site of 0.22.0 cannot replace an account beside a banking-service of this release.
- No index on the merchant of `payout_batch_attempt` yet: the check reads the attempts of one merchant, a row for each payout day.

## When to decide again

- Before a real bank is connected: the bank code, the comparison of the holder and the notice that is sent.
- When a merchant with one account that was suspended and released has to be paid without another account.
- With each later part of [#1160](https://github.com/chrysaor/jaypay-rs/issues/1160): the two banking days, the close of an attempt that is not sent, the check where the money leaves and the condition of a return.

## Links

- [#1160](https://github.com/chrysaor/jaypay-rs/issues/1160)
- [0278](0278-banking-service-chooses-the-account-of-a-payout.md), [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md)
