# 0148. The hold and the release of a top-up take a key no request id can have

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

The ledger posts the hold of a top-up whose charge or refund is in doubt under `{requestId}-held` and its release under `{requestId}-released`. A `requestId` is chosen by the caller and may hold `-`, so a top-up, a refund or any other balance change could be named after the hold or the release of another top-up, and its own entry takes that key first. The other keys the ledger builds from an id start with a prefix that ends in `:`, which a request id cannot hold. Two local reviews of [#360](https://github.com/chrysaor/jaypay-rs/issues/360) on 2026-12-12 found the collision.

## Options

1. Refuse a `requestId` that ends in `-held` or `-released`.
2. Build the keys of the hold and the release as `held:{requestId}` and `released:{requestId}` in one release.
3. Build them so over two releases: the first reads both shapes, the second writes the new one.
4. Keep the keys, and refuse to post an entry under a key that holds another entry.

## Decision

Option 3, with the check of option 4 on every posting. The reasons given in the pull request: option 1 refuses the void and the repeat of a change recorded before under such an id, which breaks the answer the contract promises to a repeat, and every route that creates a change would have to apply it, refunds included. Option 2 cannot be rolled back and breaks a deploy where instances of both releases run, which is the baseline: the release before does not read `released:{requestId}`, takes a released top-up as not released and holds it again. Option 4 alone leaves a top-up whose key is taken waiting for a person.

0.19.0:

- A top-up counts as released when the entry under `{requestId}-released` or under `released:{requestId}` has the lines of its release.
- The comparison of the bank balance counts an entry as held when it has a line of `RECHARGE_SUSPENSE`, in place of reading the end of its key.
- Every posting of a balance change, of its refund, of a top-up and of a claim compares the entry under its key with its own when the key is taken, in any order of the lines, and leaves a row in `entry_not_posted` with the reason `KEY_OF_ANOTHER_ENTRY` when they differ, in place of skipping it. The confirmations of payouts and transfers and the refunds of payments keep their own checks, since their keys start with a prefix that no request id can hold.
- The comparison leaves the adjustments of staff out of what is held.
- Holds and releases are still posted under `{requestId}-held` and `{requestId}-released`.

The release after 0.19.0, [#569](https://github.com/chrysaor/jaypay-rs/issues/569): new holds and releases are posted under `held:{requestId}` and `released:{requestId}`.

## What we gave up

- Until #569, a change named like the hold or the release of a top-up still takes its key first, and that top-up waits in `entry_not_posted` for a person, with its amount in suspense.
- The ledger will hold keys of both shapes, and reads both for a release.
- Sums of the bank comparison stored before 0.19.0 counted as held any entry whose key ended like a hold. #569 recounts them.

## When to decide again

When no top-up recorded before #569 is held or failed with a hold, the read of the old release key can go.

## Links

- [#360](https://github.com/chrysaor/jaypay-rs/issues/360)
- [#569](https://github.com/chrysaor/jaypay-rs/issues/569)
- [0147](0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md)
