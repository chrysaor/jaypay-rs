# 0138. The code of the ledger checks an entry before it is recorded, and no function or trigger of the database does

## Release

0.19.0

## Status

accepted

## Context

[#357](https://github.com/chrysaor/jaypay-rs/issues/357) is the step of the ledger after the balance rows. It was written before decision [0129](../0.18.0/0129-the-code-of-the-ledger-keeps-the-balance-row-of-a-merchant-and-no-trigger-does.md) and asked for a posting function in the database, a deferred constraint trigger that checks every entry at commit, and a role of the service without direct writes to the tables of the ledger.

In the code, the fields of `Entry` were public, so an entry could be built without a check, and the function that records an entry did not check it. An entry of an amount of 0 has no lines and was recorded as an entry without lines.

The service connects as the role that owns its tables. A role for each service is [#19](https://github.com/chrysaor/jaypay-rs/issues/19), which has no release.

## Options

1. The issue as written: a function and a trigger of the database check an entry, and the role of the service loses its direct writes.
2. The code of the service checks an entry where it is recorded, the type lets no other code build one, and the role loses its writes in this release.
3. As 2, and the role loses its writes with #19.

## Decision

Option 3. The owner chose it: the logic of the ledger stays in the code of the service, as in decision 0129, and the roles of the database are the work of #19.

- `Entry` keeps its key and its lines to itself. `Entry::postable` answers why an entry cannot be posted: no key, fewer than two lines, a line of 0, a line of the smallest number an amount can hold, an account that is not one, or lines that do not add up to 0.
- The function that records an entry takes a `Posting`, and only `Entry::posting` makes one, from an entry that is postable. An entry that was not checked does not compile as an argument, whichever store records it.
- When the check fails nothing is recorded, the request ends as a failure of the store, and the reason is logged with the key of the entry.
- The lines carry no currency, because the service has one, so the sum is one sum.

## What we gave up

- The database accepts what the code does not write through that function. A statement run by hand, or code that writes the tables directly, is not checked.
- A posted entry can be changed or deleted by the role of the service until #19.
- An entry that is not postable fails its request like a store that is down, and leaves a line of the log and no row. No request reaches it today, because every endpoint refuses an amount of 0. A step of a saga that met it would be tried again without end.

## When to decide again

- When #19 gives the service a role of its own.
- When a second currency comes: the sum is then one for each currency.

## Links

- [#357](https://github.com/chrysaor/jaypay-rs/issues/357)
- [#19](https://github.com/chrysaor/jaypay-rs/issues/19)
- Decision [0129](../0.18.0/0129-the-code-of-the-ledger-keeps-the-balance-row-of-a-merchant-and-no-trigger-does.md)
