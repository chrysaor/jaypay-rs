# A top-up could take the entry key of another

## What happened

The second local review of the follow-up of [#567](https://github.com/chrysaor/jaypay-rs/pull/567) on 2026-12-12 found that a caller could name a top-up after an entry of another top-up. The ledger posts the hold of a top-up whose refund is unconfirmed under `{requestId}-held` and its release under `{requestId}-released`. A top-up with the id `X-released` posts its credit under `X-released`. When top-up `X` then failed with its refund unconfirmed, the ledger posted nothing under `X-released`, because `record` skips a key it has, and took the key as the release of `X`. No cluster is known to have met it.

## Cause

`requestId` takes letters, digits, `-` and `_`, and the keys of the hold and the release add `-held` and `-released` to it. The keys of the other entries the ledger builds from an id start with a prefix that ends in `:`, which an id cannot hold. The entries of a top-up were left out of that rule. The rule of #567 decided that a top-up was released when a row under its release key existed, without comparing the row with the entry it would post.

## Fix

Decision [0148](../decisions/0148-the-hold-and-the-release-of-a-top-up-take-a-key-no-request-id-can-have.md), over two releases.

- Every posting of a change, a refund, a top-up or a claim compares the stored entry with its own when its key is taken. When they differ it moves nothing, leaves a row in `entry_not_posted` with the reason `KEY_OF_ANOTHER_ENTRY` and logs an `ERROR`.
- A top-up counts as released only when the entry under its release key, `{requestId}-released` or `released:{requestId}`, has the lines of its release.
- The comparison of the bank balance counts an entry as held by its line of `RECHARGE_SUSPENSE`, so a change whose id ends in `-held` is no longer counted as a held top-up.
- [#569](https://github.com/chrysaor/jaypay-rs/issues/569) posts new holds and releases under `held:{requestId}` and `released:{requestId}` in the next release, which no request id can take. Writing them in this release would let the release before hold a top-up twice after a rollback or in a mixed deploy.

A first fix refused a `requestId` that ends in `-held` or `-released`. The third review found that it refused the void and the repeat of a change recorded before under such an id, and missed refunds. A second fix wrote the new keys at once, and the fourth review found the rollback.

## Why the checks missed it

The tests of the rule used ids that `new_request_id` generates, which never end like a key of an entry. No test built two changes whose keys meet.

## What changed so it is caught next time

`tests/recharging.rs` builds a top-up named like the release of another and checks that the release is refused with the reason and moves nothing, and that a release under `released:{requestId}` counts. `tests/entry_not_posted.rs` sends a decrease under the key of a hold and checks the answer, the balance and the row. `tests/bank_balance.rs` checks that a change named like a hold is not counted as held.

## What an operator does with a cluster that ran the code

Look for a change named like the hold or the release of a top-up: `SELECT request_id FROM wallet_change WHERE request_id LIKE '%-held' OR request_id LIKE '%-released'`. For each row, read the lines under the key with `SELECT account_type, account_owner, amount FROM ledger_line WHERE entry_key = $1` and check that the entries of the top-up it names are its own. A top-up whose hold or release key another entry holds is settled with the bank by hand. A release posted without its hold is reported as a defect, because nothing corrects the ledger yet ([#34](https://github.com/chrysaor/jaypay-rs/issues/34)). An empty answer means nothing to do.
