# 0157. The public ids are four types of the crate jaypay-id in backend/libs/id

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

Decision [0144](0144-a-resource-seen-outside-gets-a-uuid-v7-public-id-and-keeps-its-bigint-key-inside.md) gives payments, refunds, payouts and remittances a public id and puts the typed ids into one crate, `jaypay-id`. Step 1 of [#557](https://github.com/chrysaor/jaypay-rs/issues/557) is that crate, and the issue leaves its place in the workspace to the PR that adds it.

The services hold the keys of payments, refunds and payouts as plain `i64` and have no type for them. remittance-service holds the id of a remittance as a `Uuid` and makes it with `Uuid::new_v4()`.

## Options

For the place of the crate, one was recorded: `backend/libs/id`, beside `backend/libs/common`, which the workspace takes as a member through `libs/*`.

For the internal ids, such as the `PaymentId(i64)` that decision 0144 names:

1. Add them to the crate now.
2. Add each with the code that first uses it.

## Decision

- The crate is `backend/libs/id`. It takes `serde` and `uuid`, and `sqlx` behind the feature `sqlx`, and nothing of `jaypay-common` or of a service. No service uses it yet, and this step changes no service.
- It holds one type for each resource: `PaymentPublicId` with the prefix `pay_`, `RefundPublicId` with `rfd_`, `PayoutPublicId` with `po_` and `RemittancePublicId` with `rem_`. A macro writes the four, and no trait stands over them, because nothing is written for all of them at once.
- `generate()` makes an id from `Uuid::now_v7()`, for a remittance too. The text of an id is its prefix and the 32 lowercase hex digits of the UUID, and it is what `Display` and serde write.
- Parsing a text and reading JSON refuse a prefix other than the one of the type, a length other than 32 digits, a digit that is not lowercase hex, so an uppercase or a hyphenated UUID too, and a UUID of a version the type does not take. `InvalidPublicId` names which of the four it was.
- A payment, a refund and a payout take a UUID v7 only. A remittance takes v4 and v7, because the v4 ids issued so far stay valid, decision 0144. A UUID whose variant is not the one of RFC 9562 is refused as a wrong version.
- `TryFrom<Uuid>` makes an id of a UUID a service already holds, under the same rule of versions, and `as_uuid()` gives the UUID back.
- With the feature `sqlx` an id is bound to and read from a `uuid` column of PostgreSQL, without the prefix. A row that holds a UUID of a version the type does not take is an error of that read and never a panic.
- Option 2 for the internal ids: the crate holds none. A type that nothing uses is not added, and the services have none to move. The PR that first passes such a key together with a public id adds it.

## What we gave up

- `PaymentId(i64)` of decision 0144 does not exist yet. Until it does, only the public id has a type of its own, and an internal key is still an `i64` that the compiler does not tell from an amount.
- Code that treats the four types alike cannot be written without a trait or another macro.
- A `uuid` column filled by something other than this crate with a UUID of another version makes every read of that row fail.
- The test of the feature `sqlx` starts a PostgreSQL container, so the tests of this small crate need Docker.

## When to decide again

When a service first needs a typed internal id, when members or merchants get a public id, or when the text of a public id changes, which must still find the ids issued before it, decision 0144.

## Links

- [#557](https://github.com/chrysaor/jaypay-rs/issues/557)
