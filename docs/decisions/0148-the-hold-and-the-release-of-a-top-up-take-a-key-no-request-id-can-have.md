# 0148. The hold and the release of a top-up take a key no request id can have

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

The ledger posts the hold of a top-up whose charge or refund is in doubt under `{requestId}-held` and its release under `{requestId}-released`. A `requestId` is chosen by the caller and may hold `-`, so a top-up, a refund or any other balance change could be named after the hold or the release of another top-up, and its own entry takes that key first. The other keys the ledger builds from an id start with a prefix that ends in `:`, which a request id cannot hold. Two local reviews of [#360](https://github.com/chrysaor/jaypay-rs/issues/360) on 2026-12-12 found the collision.

## Options

1. Refuse a `requestId` that ends in `-held` or `-released`.
2. Build the keys of the hold and the release as `held:{requestId}` and `released:{requestId}`, and still read a release posted under the old key.
3. Keep the keys, and refuse to post an entry under a key that holds another entry.

## Decision

Option 2, with the check of option 3 behind it. The reasons given in the pull request: option 1 refuses the void and the repeat of a change recorded before the release under such an id, which breaks the answer the contract promises to a repeat, and every route that creates a change would have to apply it, refunds included. Option 2 needs no rule of the API, because no request id can hold `:`. Option 3 alone leaves the top-up stuck.

- A new hold is posted under `held:{requestId}` and a new release under `released:{requestId}`.
- A top-up counts as released when the entry under `released:{requestId}` or under `{requestId}-released` has the lines of its release, so a top-up released before this release is not held again.
- The comparison of the bank balance counts an entry as held when it has a line of `RECHARGE_SUSPENSE`, in place of reading the end of its key.
- An entry whose key holds an entry of other lines is not posted and leaves a row in `entry_not_posted` with the reason `KEY_OF_ANOTHER_ENTRY`.

## What we gave up

- The ledger holds keys of both shapes for the holds and the releases of top-ups, and reads both for a release.
- A held top-up from before this release is released under the new key, so its hold and its release have keys of different shapes.

## When to decide again

When no top-up recorded before this release is held or failed with a hold, the read of the old release key can go.

## Links

- [#360](https://github.com/chrysaor/jaypay-rs/issues/360)
- [0147](0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md)
