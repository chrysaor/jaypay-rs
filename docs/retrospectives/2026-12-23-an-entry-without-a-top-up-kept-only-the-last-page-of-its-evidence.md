# An entry without a top-up kept only the last page of its evidence

## What happened

The check of the top-ups against the ledger keeps one finding for all entries of an id that wallet-service has no top-up for, with the entries as evidence in the column `ledger`. When those entries were on different pages of the journal, the finding showed only the entries of the last page. With the entries `<id>`, `held:<id>` and `released:<id>` on three pages, it showed `released:<id>` alone.

The finding, its count and the alert were right. Only what an operator reads was incomplete. We found it on 2026-12-23 while designing how an operator accepts a finding for [#688](https://github.com/chrysaor/jaypay-rs/issues/688). It reached `develop` with [#882](https://github.com/chrysaor/jaypay-rs/pull/882) and is in no release.

## Cause

The journal is walked in the order of its keys, 1,000 entries at a step, and the keys of one top-up begin differently, so they are far apart. Each step wrote its finding with the entries of its own page, and the write replaced the evidence of the step before it in the same pass.

## Fix

A step that finds the same id again in the same pass adds its entries to the evidence. The first step of the next pass still replaces it. The evidence stays cut at 4,000 characters.

## Why the checks missed it

`the_entries_of_one_top_up_alone_on_three_pages_are_one_finding_seen_once` had exactly this case and compared the id, the kind and the number of passes. The only test that read the evidence asked that it was not empty.

## What changed so it is caught next time

The same test now expects each of the three entries once in the evidence, and the same evidence after a second pass. It failed before the fix.

## What an operator does with a cluster that ran the code

Nothing. The next pass writes the whole evidence.
