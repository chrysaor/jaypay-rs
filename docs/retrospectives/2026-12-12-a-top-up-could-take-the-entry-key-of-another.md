# A top-up could take the entry key of another

## What happened

The second local review of the follow-up of [#567](https://github.com/chrysaor/jaypay-rs/pull/567) on 2026-12-12 found that a caller could name a top-up after an entry of another top-up. The ledger posts the hold of a top-up whose refund is unconfirmed under `{requestId}-held` and its release under `{requestId}-released`. A top-up with the id `X-released` posts its credit under `X-released`. When top-up `X` then failed with its refund unconfirmed, the ledger posted nothing under `X-released`, because `record` skips a key it has, and took the key as the release of `X`. No cluster is known to have met it.

## Cause

`requestId` takes letters, digits, `-` and `_`, and the keys of the hold and the release add `-held` and `-released` to it. The keys of the other entries the ledger builds from an id start with a prefix that ends in `:`, which an id cannot hold. The entries of a top-up were left out of that rule. The rule of #567 decided that a top-up was released when a row under its release key existed, without comparing the row with the entry it would post.

## Fix

Decision [0148](../decisions/0148-the-hold-and-the-release-of-a-top-up-take-a-key-no-request-id-can-have.md).

- A new hold is posted under `held:{requestId}` and a new release under `released:{requestId}`. No request id can hold `:`, so no change can take these keys.
- A top-up counts as released only when the stored entry under its release key, new or old, has the lines of its release.
- The comparison of the bank balance counts an entry as held by its line of `RECHARGE_SUSPENSE`, so a change whose id ends in `-held` is no longer counted as a held top-up.
- A posting whose key holds an entry of other lines is not skipped. It leaves a row in `entry_not_posted` with the reason `KEY_OF_ANOTHER_ENTRY`, logs an `ERROR` and moves nothing.

A first fix refused a `requestId` that ends in `-held` or `-released`. The third review found that it refused the void and the repeat of a change recorded before under such an id, and missed refunds, so it was replaced.

## Why the checks missed it

The tests of the rule used ids that `new_request_id` generates, which never end like a key of an entry. No test built two changes whose keys meet.

## What changed so it is caught next time

`tests/recharging.rs` builds a top-up named like the old release key of another and checks that the other is still held and released, and that a release under the old key counts. `tests/bank_balance.rs` checks that a change named like a hold is not counted as held.

## What an operator does with a cluster that ran the code

Look for a change named like the hold or the release of a top-up: `SELECT request_id FROM wallet_change WHERE request_id LIKE '%-held' OR request_id LIKE '%-released'`. For each row, read the lines under the key with `SELECT account_type, account_owner, amount FROM ledger_line WHERE entry_key = $1` and check that the entries of the top-up it names are its own. An empty answer means nothing to do.
