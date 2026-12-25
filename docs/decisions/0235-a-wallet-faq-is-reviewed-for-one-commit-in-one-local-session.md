# 0235. A wallet FAQ is reviewed for one commit in one local session

## Release

0.22.0 (unreleased)

## Status

proposed

## Context

A reviewer needs to know which instructions will appear after registration. The wallet procedure and its state table can change between reviews.

## Options

A local file of approved answers would survive a restart. It would also require durable withdrawal and recovery rules before a restored file could be trusted. A session can instead discard its index and start with a new draft each time.

## Decision

Rehearse one FAQ in memory. Match both embedded documents to one local Git commit. Bind review and registration to that commit and the draft in this process. Recheck the revision, expiry and reader access at search and citation lookup. Withdrawal clears the index and ends the draft. Keep the two manual sources available.

## What we gave up

A restart requires fresh approval. A terminal participant can play any role. A copied Git URL still works for someone with repository access.

## When to decide again

Before shared use, choose authenticated roles, durable withdrawal and an audit store. Measure real operator lookup time against manual access before selecting a search engine.

## Links

- [#953](https://github.com/chrysaor/jaypay-rs/issues/953)
- [Local review](../../agent/docs/guides/wallet-review.en.md)
