# 0272. An open reservation is granted again, and a key is sent only while the bank has no record of it

## Release

0.23.0 (unreleased)

## Status

accepted, the account as a term of the request superseded by [0278](0278-banking-service-chooses-the-account-of-a-payout.md): the request names no account, and banking-service binds the attempt to the current account of the merchant. One key for one payment and D3 superseded by [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md): the key belongs to a batch, and the next batch pays what the bank refused

## Context

[0206](archive/0.22.0/0206-recover-a-prepared-payout-without-repeating-permission-to-send.md) gave the permission to send to the winning call once and left every other case to a trusted recovery worker. [0228](archive/0.22.0/0228-bankings-first-dispatch-grant-keeps-the-original-control-version.md) proposed that the worker asks with the control version the attempt was recorded with. The worker was never built: no product code calls `recover` of banking-service, and payment-service sends a preparation once in the life of a payment.

So a payout of the new sender that stopped once has no way on. The design for [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) read five such states in the code:

| State | How it comes about | Why it stays |
| --- | --- | --- |
| Recorded | The revision of the control changed after P1 | payment-service does nothing when the revision of P1 is not the current one |
| Requested | The preparation did not reach banking-service | A claimed payment is not started again, and the inquiry finds nothing |
| Attempted | The ledger refused for a stop, a limit or a deciding run, or did not answer | A repeat only inquires |
| Granted | The answer with the grant was lost, or the process ended before the booking | The ledger answers `INQUIRE_ONLY`, and the reservation counts as unresolved for good |
| Refused | The bank refused | Nothing tells the ledger, and the reservation counts as unresolved for good |

The revision rises with a stop, a lift, a finding, a correction and the start and the publication of a deciding round, so with deciding rounds it rises twice every 60 seconds. The new sender has to become the only one, because [#961](https://github.com/chrysaor/jaypay-rs/issues/961) and [#735](https://github.com/chrysaor/jaypay-rs/issues/735) need a receipt and a second gate for every payout. When the design was written nothing had been run. These states come from reading the code.

## Options

1. Build the recovery worker of 0206 with the version of 0228. It leaves a stop and its lift, a deciding round and a lost grant where they are: the ledger refuses the older revision, and a reservation that exists answers an inquiry only.
2. Remove only the comparison of the revision in payment-service. That frees the recorded state alone.
3. Grant an open reservation again, and let the record of the bank decide whether the key is sent.
4. Option 3 with an id for each life of the database of banking-service. A person has to change it after a restore, and nothing shows that it was forgotten. In 0.23.0 the bank is a table in that database, and a restore takes the booking back with the record.
5. Option 3 with a second key for a refused payout in 0.23.0. Four tables of the ledger have the payment as their primary key, and 0.22.0 reads them in three more places.
6. Give the old sender a receipt. Two senders stay, and the old one has no second gate for #735.
7. Move the old payouts into the new form by a migration. It would invent grants and receipts that never were.

## Decision

On 2026-12-27 the owner approved option 3 and the five answers below. Limits above zero and turning the sender on are not approved. Each is asked on its own, and the merge of the removal is confirmed again.

One payment goes to the bank under one key, `settlement-<id>`, and that key goes at most once. banking-service sends only in the transaction that, under the lock of the key, found no record of the bank for it. Just before, the ledger has to answer under the current control that the reservation of the payment is open. Without a reservation the ledger makes one only while the gate is open and the limits have room. With one it grants again and charges nothing.

A reservation is open when it has the same payment, key, account and amount, when no receipt, cancellation, hold or return exists, and when its incarnation and that of the request are the current one.

- **payment-service** reads the control in every run and sends the same preparation for each payment whose P1 is recorded and that has no outcome, with the control numbers it just read and the revision of P1 for the obligation.
- **banking-service** records the attempt if none exists, only inquires when the key has a record of the bank, evidence other than the answer that the bank never received it, a delivery or a case, and asks the ledger otherwise. An attempt and a request are the same when the payment, the merchant, the account, the amount, the currency, the incarnation and the revision of the obligation agree. The revision of the control is not compared. The transaction that books writes the revision of the reservation, which the answer of the ledger carries, into the attempt. The `recover` calls are removed.
- **The ledger** looks at the gate before it looks for the reservation, so a grant is never repeated under a stop, a deciding run or an older revision.
- **A refusal of the bank** is delivered to the ledger as proof that nothing moved and nothing will. The reservation closes and its unresolved usage is released once. The charge of the round stays.
- **A deciding round** starts only while no stop of a staff member is open and the limits are whole. Otherwise the slot runs the reconciliation without touching the control. A deciding run that stands is always taken over by its successor, under a stop too. A failed run still leaves its hold.

This supersedes 0228. In 0206 it replaces the sentence "Only the winning call can receive permission once" and the recovery worker: the same caller repeats, and a grant is unused while its reservation is open and the bank has no record of the key. It adds one exception to "never updates": the control revision of an attempt. The rest of 0206 stands. A returned payout is not sent again, and a hold that arrives after the matching still counts as unresolved, as in [0230](archive/0.22.0/0230-a-reserved-payout-is-matched-only-with-the-line-its-receipt-names.md).

| # | Answer of the owner |
| --- | --- |
| D1 | A payout that waited for a stop or a limit leaves by itself once the stop is lifted or the limit has room |
| D2 | A grant that is shown to be unused may be used again. banking-service gets no id for the life of its database |
| D3 | 0.23.0 closes a refused payout and releases its unresolved usage. Sending it again under a new key is designed apart for 0.24.0 |
| D4 | The old code and its switches go in 0.23.0, the old tables and columns in 0.24.0. The route of P1 gets a new name, and the change of senders happens inside a global stop |
| D5 | Opening payouts again after a restore of the ledger database belongs to [#911](https://github.com/chrysaor/jaypay-rs/issues/911) |

The [models](../models/settlement-gate/README.md) were changed before the code. They hold the rule, the weaker rules that have to keep failing and the witnesses.

## What we gave up

- Until 0.24.0 a refused payout ends there. The old sender sent it again by itself once the merchant registered another account, and a staff member could send it again. Both are gone for one release, and a merchant that gave a wrong account does not get that payout until then.
- A payout that waited leaves without a person after the lift. The look at the limits before the lift is the last check of a person.
- One payout still leaves when a stop commits between the answer of the ledger and the booking, as in 0206.
- After a restore of the ledger database every payout of the new sender stops. The rows of the limits and the recorded obligations belong to the old incarnation, and no procedure opens them. No money moves twice.
- When all three services are rolled back to 0.22.0 and the stop is lifted, the old sender pays. Only the procedure prevents it: the stop stays for as long as the rollback does.
- A payout whose merchant changed the account while it waited stays bound to the account of its attempt, and one that cannot use it waits in a list for a person. The new sender has no action for a person yet.
- An attempt is no longer kept wholly as it was recorded.
- The repeats of waiting payouts queue at the one lock of the budget. That load is not measured yet.
- The models do not prove the three services together and show no absence of deadlock.

## When to decide again

- Before a real bank is connected. Two conditions hold for that issue. Before banking-service sends under a reservation that was granted again, it asks the bank for the key and has to learn that the bank never received it. And it commits that the key went out before it calls the bank, and that issue decides what happens to a key whose process ended in between. That the bank carries out one key once is a contract with the bank.
- In 0.24.0, with the design of the new key for a refused payout and the removal of the old tables.
- In #911, for the restore of the ledger database.
- When a case of the models or the first test of a PR of #1073 disproves a state above.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073), [#961](https://github.com/chrysaor/jaypay-rs/issues/961), [#735](https://github.com/chrysaor/jaypay-rs/issues/735), [#911](https://github.com/chrysaor/jaypay-rs/issues/911)
- [0206](archive/0.22.0/0206-recover-a-prepared-payout-without-repeating-permission-to-send.md), [0228](archive/0.22.0/0228-bankings-first-dispatch-grant-keeps-the-original-control-version.md), [0244](0244-two-logins-for-a-payout-limit.md), [0245](0245-release-unresolved-usage-on-a-proven-cancellation.md)
