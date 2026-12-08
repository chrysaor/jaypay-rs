# 0087. money-service becomes the ledger, the top-up flow leaves it, and the journal is the authority

## Release

0.16.0 (unreleased)

## Status

accepted

## Context

[#291](https://github.com/chrysaor/jaypay-rs/issues/291) asks what the services must become so that cards, refunds, currencies and credit fit without a rewrite. For money that means one authority, whatever the payment method.

money-service already writes the balance of a wallet and the journal entry in one transaction of one database, and payment-service and remittance-service already call it over HTTP with a request id they stored first. What it holds besides the ledger is the top-up saga, whose state changes in the transaction that credits the wallet. Only a wallet has a row for its balance, the sum of an entry to zero is kept by the constructors of `Entry` and not by the database, and no money can be set aside without being moved.

A design review that the owner asked for on 2026-12-07 named the options, and a second round on 2026-12-08 answered five questions about them. The owner approved the result on 2026-12-08.

## Options

- A ledger module inside money-service, and nothing else.
- A remote journal while the wallet balance stays with another writer.
- A new ledger service with its own database, filled by a shadow copy and a cutover.
- money-service becomes the ledger and the top-up flow moves out.

## Decision

money-service becomes the ledger and the top-up flow moves out, in steps that each release on their own.

- The database of money-service, its journal keys, its balances and the results of every earlier request id stay where they are. No journal is copied.
- The journal is the authority for money that moved. A balance row and a hold are state that the transaction of the entry keeps. Kafka, a read model and ClickHouse never approve a debit.
- A wallet and the payables of a merchant have a balance row with a booked and a reserved amount. An account that no command spends from, such as the fee revenue and the bank, stays a sum of its lines, so that every payment does not lock one row. Every account has an identity with a currency, and nothing converts a currency yet.
- A narrow posting function in the database writes the entry, the balances, the result of the command and the outbox message. A deferred constraint trigger checks each entry again at commit. The role of the service loses direct writes to the tables of the ledger one release after the function arrives, because the release before still writes them directly.
- A command has one identity and a fingerprint of its payload. The same command answers the stored result, another payload under that identity is refused, and a caller can ask for the result by the identity.
- The events of a wallet are a history, written from the accepted command in its transaction. They do not decide the balance. This narrows decisions [0034](archive/0001-0050/0034-state-is-event-sourced-on-a-store-of-our-own.md) and [0035](archive/0001-0050/0035-a-wallet-records-an-event-for-each-reason-its-balance-changes.md) for the wallet, and [#159](https://github.com/chrysaor/jaypay-rs/issues/159) keeps the reader of the events and drops the decision from them.
- When the saga moves out, it stores its step and the identity before the call, treats a timeout as unknown, and never refunds the bank because a deadline passed while the credit is unknown. The ledger decides between the credit and the void under one identity. The flows that have not ended are handed over under their ids in a maintenance window, the old workers are stopped, and the accounts are compared before and after.

The remote journal with a second writer of balances was refused, because it turns the one transaction of balance and entry into two writes. The new database was refused, because the copy, the comparison and the cutover of the journal buy nothing when the journal can stay.

## What we gave up

- A top-up gains a remote call and a state in which the credit is not known, with its alert and its review.
- A part of the rules of posting lives in PL/pgSQL and changes only by a migration.
- The ledger inherits the schema and the names that came from the Java version.
- The wallet is not decided from its events, so the service does not practice optimistic concurrency on an event stream for money.

## When to decide again

When the writes of one database reach their limit, when a currency needs a ledger of its own, or when a payment method needs an authority the ledger cannot be.

## Links

- [#291](https://github.com/chrysaor/jaypay-rs/issues/291)
- The steps: [#355](https://github.com/chrysaor/jaypay-rs/issues/355), [#356](https://github.com/chrysaor/jaypay-rs/issues/356), [#357](https://github.com/chrysaor/jaypay-rs/issues/357), [#358](https://github.com/chrysaor/jaypay-rs/issues/358), [#359](https://github.com/chrysaor/jaypay-rs/issues/359), [#360](https://github.com/chrysaor/jaypay-rs/issues/360)
- [#159](https://github.com/chrysaor/jaypay-rs/issues/159)
