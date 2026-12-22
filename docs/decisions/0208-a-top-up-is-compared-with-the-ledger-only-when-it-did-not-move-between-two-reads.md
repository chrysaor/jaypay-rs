# 0208. A top-up is compared with the ledger only when it did not move between two reads

## Release

0.22.0 (unreleased)

## Status

proposed

## Context

[#688](https://github.com/chrysaor/jaypay-rs/issues/688) asks that each business service and the ledger are reconciled item by item in both directions, wallet top-ups among the first. It names a comparison of bounded manifests of both sides on a shared logical cut-off, each with its own watermark and generation, a digest of each item, and `INCOMPLETE` for a missing page or an unknown boundary. wallet-service and money-service have a database each, so no transaction reads both, and a top-up moves while it is read.

## Options

1. Read both sides at one shared cut-off and compare the two manifests, as the issue names it.
2. Read wallet-service, then the ledger, then wallet-service again, one top-up at a time, and compare only a top-up that did not move in between.

## Decision

Propose option 2. The owner approved the order of the reads, wallet-service, the ledger, wallet-service, in the design review of [#688](https://github.com/chrysaor/jaypay-rs/issues/688). The owner has not confirmed yet that what stands in for the cut-off, the digest and the generation, with what it does not prove, closes the top-up part of the issue.

- **One top-up.** A pass reads the top-up with the version of its saga and the lease of an action on its review, asks [`POST /ledger/top-up-records`](../api-contract.md#post-ledgertop-up-records), and reads the top-up again. When the two reads are equal, the verdict is a fact about the moment the ledger was read. When they differ, the top-up is not judged: it is kept as `NOT_COMPARED` and read once more in the same pass.
- **The other direction.** The pass walks the journal with [`GET /ledger/top-up-entries`](../api-contract.md#get-ledgertop-up-entries) and looks for the top-up of each entry in its own database after the page arrived. The comparison ends at the last top-up that existed when the walk ended.
- **In place of a digest**, each field of the answer is compared, and the ids of the answer must be the ids asked. **In place of a missing page**, money-service counts the rows of a page apart and the pages must join. **In place of a watermark of both sides**, the pass notes when the watermark of the ledger is smaller than in the answer before. **In place of a generation**, the id of the pass, whose steps commit once.
- **`PASS`** needs a walk that reached its end, no top-up left `NOT_COMPARED` and no watermark that went back. Anything else that found nothing is `INCOMPLETE`.

## What we gave up

A `PASS` does not say that all top-ups agreed at one moment, or that they agree now. A restore or a failover of the ledger is noticed only when the watermark goes back, and a restore of the database of wallet-service is not noticed. The pass trusts money-service for what a page of the journal holds, and does not detect an answer changed on its way. [limitations](../limitations.md#wallet-service) lists these.

## When to decide again

When a restore of the ledger is rehearsed, [#679](https://github.com/chrysaor/jaypay-rs/issues/679), or when the same reconciliation is built for payments, refunds, payouts and remittances, the other parts of [#688](https://github.com/chrysaor/jaypay-rs/issues/688).

## Links

- [#688](https://github.com/chrysaor/jaypay-rs/issues/688)
- [0209](0209-a-pass-over-the-top-ups-goes-on-across-instances-and-a-finding-is-cleared-only-when-seen-mended.md)
