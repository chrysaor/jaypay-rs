# 0229. Agent guides in three languages

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

The owner wants operators to use the agent guides in their own language. The English check rejects Hangul outside the Korean architecture views.

## Options

- Keep translations outside this repository.
- Maintain the three guides together and test their examples against the same sources.

## Decision

Write the English guide first, then the Japanese and Korean translations. Group files by purpose under `agent/docs/`. Allow Hangul only in the Korean Markdown translations there, named `*.ko.md`. The wallet exercise checks that the examples in each guide retrieve the same sections.

## What we gave up

Changes to an example need review in three languages. Matching citations cannot establish that the translations mean the same thing.

## When to decide again

Review the scope when another language or a separate translation workflow is needed.

## Links

- [#953](https://github.com/chrysaor/jaypay-rs/issues/953)
