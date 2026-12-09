# 0118. The identity and the result of a financial command are kept as long as the financial record

## Release

0.17.0 (unreleased)

## Status

accepted

## Context

[#359](https://github.com/chrysaor/jaypay-rs/issues/359) said that the identity of a command is kept longer than any retry of a workflow and longer than a consumer keeps the ids it received. The review of the ledger plan of 2026-12-09 asked for more: keep the identity, the fingerprint and the final result for the lifetime of the financial record, and protect a void and a final refusal the same way, because a command whose record was deleted runs as a new command when it comes again, from a late retry, from an operator who sends it again, or from a restored backup.

## Options

- **Delete the record after a fixed time.** The table stays small. A command that comes after that time runs again, unless the ledger also refuses commands above an age.
- **Keep a small row without an end.** A late command is always answered with the stored result. The table grows with every command.
- **Keep the row, and refuse a command above an age.** A second guard. The age would come from the caller and needs a design of its own.

## Decision

A small row is kept without an end: the caller, the type, the stable business id, the fingerprint of the payload and its version, the final result, the journal entries if any, and the times. A void and a final refusal have a row too, because they have no journal entry. The full answer is not kept. The owner accepted this on 2026-12-09. [#355](https://github.com/chrysaor/jaypay-rs/issues/355) builds the record. The time is a technical choice and says nothing about a legal retention period.

## What we gave up

- A table that only grows, which some day needs partitions or an archive.

## When to decide again

When the size of the record of commands becomes a cost, or when a rule from outside sets a retention period.

## Links

- [#359](https://github.com/chrysaor/jaypay-rs/issues/359)
- [#355](https://github.com/chrysaor/jaypay-rs/issues/355)
- [#291](https://github.com/chrysaor/jaypay-rs/issues/291)
