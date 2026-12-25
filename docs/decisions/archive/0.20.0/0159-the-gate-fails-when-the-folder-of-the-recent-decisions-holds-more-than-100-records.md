# 0159. The gate fails when the folder of the recent decisions holds more than 100 records

## Release

0.20.0

## Status

The limit remains accepted. [Decision 0202](../0.22.0/0202-archive-decisions-by-release.md) supersedes the archive layout.

## Context

[The README of the records](../../README.md#archive) said that once the folder holds more than 100 records, the PR that adds the next one moves the 50 oldest to `archive/NNNN-MMMM/`. The folder held 104 records, and the PRs that added the last ones moved none, because the gate did not check it. [#667](https://github.com/chrysaor/jaypay-rs/issues/667) asks for the move and for a check, so that the rule does not rely on memory again.

## Options

One was recorded: `make verify STEPS=docs` fails when the folder holds more than 100 records.

## Decision

- `scripts/verify/check-docs.py` counts the files of `docs/decisions/` whose name starts with four digits and fails above 100. Its message names the 50 oldest, the folder of the archive they move to, and what else the move changes.
- The rule of the README changes with it: the folder holds 100 records at most, and the PR that would add the 101st moves the 50 oldest. Before, the 101st was allowed and the PR after it moved them.
- `scripts/verify/verify-selftest.sh` plants records up to 101 and expects the step `docs` to fail.
- The PR of #667 moves the records `0051` to `0100`, 48 files because the numbers 0057 and 0082 were never used, to `archive/0051-0100/` with a `README.md` of their rows, and changes every link to them, the translations of the architecture views included.

## What we gave up

- The check counts the records and nothing else. A moved record whose links were not changed is found only where another check reads links, as the one of the architecture views does.
- The PR that adds the 101st record also carries the move of 50 files and the change of every link to them.

## When to decide again

When a check reads the links of every document.

## Links

- [#667](https://github.com/chrysaor/jaypay-rs/issues/667)
