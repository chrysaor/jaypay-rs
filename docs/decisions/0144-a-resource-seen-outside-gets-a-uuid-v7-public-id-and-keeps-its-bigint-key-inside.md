# 0144. A resource seen outside gets a UUID v7 public id and keeps its bigint key inside

## Release

0.19.0

## Status

accepted

## Context

The ids of payments, refunds and payouts are `bigint` identity values of PostgreSQL, and a merchant sees them in the API, the webhooks and the SDK. The difference between two of them gives an estimate of how many payments were made in between, an estimate only, because rollbacks and sequence caching leave gaps. A split of a service or a move of a database also carries the numbering along.

Those keys are bound into the schema: foreign keys of payment-service, the entry keys of the ledger such as `payout:<payment id>`, the cursor of the merchant lists and the `number` type of the SDK. Remittances already have `uuid` v4 ids, and checkout sessions a random `cs_` id.

## Options

1. Option A: keep the `bigint` primary keys and add a `public_id uuid` column for the outside.
2. Option B: option A for the existing tables, and a UUID v7 primary key for a new independent domain.
3. Option C: replace every primary key with a UUID v7.

For the text of a public id: a prefix and 32 hex digits, a prefix and 26 base32 characters (TypeID), or a prefix and the hyphenated UUID.

## Decision

The owner decided on 2026-12-12, from a written review of the options:

- The existing payment tables take option A and a new independent domain takes option B. No primary key of an existing table is replaced, and no issued UUID v4 is replaced.
- Payments, refunds and payouts get a public id made from UUID v7. A remittance created from then on gets a v7 id, and the old v4 ids stay valid. Members and merchants get one later, when needed.
- A public id is a prefix, `pay_`, `rfd_`, `po_` or `rem_`, followed by 32 hex digits. PostgreSQL stores it as `uuid`, without the prefix.
- The crate `jaypay-id` holds the generation, the prefixes, the parsing, serde and an optional sqlx feature, and nothing of the layers above. Internal and public ids are different types, such as `PaymentId(i64)` and `PaymentPublicId(Uuid)`. Parsing accepts v4 and v7 for a remittance and only v7 for the other resources.
- Rust makes the id with `Uuid::now_v7()` before the insert, so the outbox event and the answer of the same transaction carry it. No database default or trigger makes it.
- An issued public id never changes. A later text form must still find the ids issued before it.
- A read by public id checks the owner as a read by internal id does. The id is not an access right.
- The rollout is forward-only: a nullable column with a unique index that new rows fill, a batch job in service code that can run again and never overwrites an id, `NOT NULL` once the previous release is checked on the schema and no row is null, the SDK on string ids, and the numeric ids removed from the outside only after the API version rule of decision [0095](archive/0051-0100/0095-where-the-sdk-is-published-and-how-its-versions-and-the-versions-of-the-api-are-named.md) is decided.
- The ledger entry keys, the ledger sequence, the aggregate versions, the outbox event ids of outlast, the checkout session ids, API keys and tokens stay as they are. UUID v7 orders ids by the millisecond only, so no order of transactions is read from it.

## What we gave up

- Two keys for each of these resources, an extra unique index, and one lookup by public id on each request from the outside.
- Every path to the outside has to be checked, not only the answers: webhooks, event contracts, SDK types, page cursors, error messages and merchant CSV exports.
- A UUID v7 shows when its row was made, to the millisecond. The answers of these resources already carry that time.
- A new domain with a UUID v7 key that refers to an old table also holds that table's `bigint`.

## When to decide again

When payment-service or the ledger is split onto its own database, sharded, or needs ids made without a database, reconsider replacing the primary keys. The outbox event ids stay v4 until outlast offers v7.

## Links

- [#557](https://github.com/chrysaor/jaypay-rs/issues/557)
