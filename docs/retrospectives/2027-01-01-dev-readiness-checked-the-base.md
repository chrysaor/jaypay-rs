# Dev readiness checked the base instead of the proposed values

## What happened

In an offline rehearsal we supplied the same environment commit to GitOps comparison and Dev readiness. Comparison reported the planned additions. Readiness reported missing inputs that were present in the proposal.

## Cause

Only the comparison read `PARITY_CANDIDATE`. Readiness always staged the local `origin/main`. The comparison could also accept an annotated tag object and report its ID while reading the commit it pointed to.

## Fix

Both commands require a full commit ID when given a proposal. Git reads ignore local replacement objects so the reported commit identifies the tree being checked. Omitting the proposal keeps the original base check. Review inventory changes separately before relying on a readiness result.

## Why the checks missed it

Tests covered rendered settings and inventory differences separately. They did not check which revision each command selected.

## What changed so it is caught next time

The readiness test keeps the base, proposal and checkout at three different commits. Invalid inputs must fail before rendering. Comparison also rejects a resolved commit that differs from the requested ID.
