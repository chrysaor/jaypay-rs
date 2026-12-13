# 0155. A large feature or a change of the architecture is validated in three steps and the owner confirms it before the merge

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

The owner set the target architecture of JayPay on 2026-12-09, and [#609](https://github.com/chrysaor/jaypay-rs/issues/609) names it in the index of the architecture views. The owner wants each large step toward it checked before it stays: whether it was built as meant, whether it is worth releasing, and, when it is not, to drop it and find another way. The owner wants to confirm the validated result before it is merged.

## Options

1. A large change merges once CI passes and the review is answered, like every other pull request.
2. A large change answers three steps of validation in its pull request description and waits for the confirmation of the owner before the merge.

The owner chose 2, as a rule and not as a section of the pull request template.

## Decision

- A large change is a new feature that a user or an operator sees as a whole, a new service or component, or a change of what a Target Architecture section of [the architecture views](../architecture/README.md#how-a-large-change-is-validated) describes.
- When the owner asks for a feature, the agent that builds it says whether it counts as a large change, and the owner corrects that when it is wrong.
- Its pull request description answers the three steps: what shows that it does what its issue asked, what it was measured against and whether it is worth releasing, and, when it is not, that it is closed and what was learned.
- It is merged only after the owner confirms it in the conversation, even when every check passed and the review is answered. `CLAUDE.md` holds the rule for the agents.
- A change that is not worth releasing is closed, and its issue keeps what was learned and the other way that is looked for.

## What we gave up

- A large change waits for the owner after CI, so it reaches `develop` later and can need more merges of `develop` while it waits.
- A pull request holds more text: the measurement of step 2 is work of its own.
- Which change is large is a judgement of the agent, and a wrong one shows only when the owner notices it.

## When to decide again

- When the confirmation of the owner keeps large changes open long enough to slow the releases.
- When others than the owner merge into `develop`.
