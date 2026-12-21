# 0201. Cash matching checks the expected bank statements

## Release

0.22.0

## Status

proposed

## Context

A self-consistent older statement can satisfy the arithmetic checks. Changing a request ID may also leave every total unchanged, even though it links the bank transaction to a different movement. Cash matching needs evidence of the expected issue and an independently established previous closing balance. See [#687](https://github.com/chrysaor/jaypay-rs/issues/687) and [decision 0200](0200-cash-reconciliation-allocates-each-movement-once.md).

## Options

1. Choose the highest revision among the received statements and check its arithmetic.
2. Supply the expected issue for each day and the preceding close independently of what arrived, and verify the chain before matching.

## Decision

Use option 2 for the domain matcher. The caller supplies the source and target statement identity, a reference to a prior close from that source, and one expected statement identity, document ID and digest per day. The verifier checks the received statements against this inventory and walks consecutive calendar days in order from the prior close through the target. Each day must open at the preceding close and pass the statement controls. A bank transaction number can occur only once across the verified days. Input order and repeat deliveries of the same verified content have the same result. A stale issue, conflicting delivery, gap or missing anchor leaves the source incomplete.

The digest is SHA-256 over a versioned encoding of the normalized data. Start with the bytes of `jaypay.statement.v1` and a zero byte. Encode the source, document ID, control identity, control count, gross credits and debits, statement identity, opening balance and closing balance in that order. Append the lines in ascending transaction number order. Each line encodes its statement identity, transaction number, request ID, signed amount and booking instant.

Encode text as an unsigned 64-bit byte length followed by its UTF-8 bytes. An identity encodes the account, currency, signed 32-bit Julian day and signed 32-bit revision. Use an unsigned 64-bit count, signed 128-bit gross totals, signed 64-bit balances, transaction numbers and line amounts, and signed 128-bit Unix nanoseconds. All integers use big-endian byte order.

## What we gave up

The result depends on the caller obtaining the current day-by-day inventory and the opening reference from trusted evidence. The digest compares normalized content. Bank authentication and the freshness of the inventory need their own evidence.

## When to decide again

Before connecting the matcher to an intake worker, establish how to authenticate the source and identify its current issues. Recheck the evidence atomically with allocation writes so a correction cannot invalidate it between verification and storage. The live comparison continues under its existing decisions.

## Links

- [#687](https://github.com/chrysaor/jaypay-rs/issues/687)
