# 0205. The rules for agents state the outcome and the limits

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

`CLAUDE.md` is read at the start of every agent session. It described a change as eleven ordered steps, most of which [CONTRIBUTING.md](../../CONTRIBUTING.md#making-a-change) also held, and the two had started to differ. The owner asked for rules built on the goal, the necessary limits, measurable acceptance criteria and verification by the agent, without steps that the agent can decide for itself, and with the safety limits kept. [#867](https://github.com/chrysaor/jaypay-rs/issues/867)

## Options

1. Keep the eleven steps and correct the differences.
2. State the goal, who decides what, the conditions for done and when to stop in `CLAUDE.md`, and keep the procedure in `CONTRIBUTING.md` alone.

## Decision

Use option 2. The agent chooses the method and merges a change that is not large. A large change needs the owner on its design before the code and again before the merge. [0155](archive/0.20.0/0155-a-large-feature-or-a-change-of-the-architecture-is-validated-in-three-steps-and-the-owner-confirms-it-before-the-merge.md) asked only for the second confirmation. `master`, tags, releases, changes in AWS and the deletion of data need the owner every time.

The code rules and the rules for the schema, secrets, documents and dependencies stay as they were.

## What we gave up

An agent that reads only `CLAUDE.md` no longer finds the commands of each step there and has to open `CONTRIBUTING.md`. The conditions for done that no check enforces, such as a test that failed before the change, still rest on the agent and the review.

## When to decide again

When agents miss a condition for done or a step of `CONTRIBUTING.md` more than once, or when a check can enforce one of the conditions.

## Links

- [#867](https://github.com/chrysaor/jaypay-rs/issues/867)
- [0155](archive/0.20.0/0155-a-large-feature-or-a-change-of-the-architecture-is-validated-in-three-steps-and-the-owner-confirms-it-before-the-merge.md)
