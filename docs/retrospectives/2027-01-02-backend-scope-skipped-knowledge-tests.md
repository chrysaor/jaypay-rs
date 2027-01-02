# Backend scope skipped the knowledge tests

## What happened

A local check at `f73004a2` reproduced the CI decision for a change confined to `agent/`. The backend selection returned `affected=none`, so the remaining backend group reported `work=false` and skipped `make knowledge`.

## Cause

CI placed the knowledge workspace test in a backend job and tied execution to the affected backend crates. Changes to the separate Rust workspace did not select a backend crate.

## Fix

Run `make knowledge` in a dedicated CI job so it runs even when the backend selection is empty.

## Why the checks missed it

The CI verifier checked how backend packages were split and selected. It did not require a knowledge job independent of those packages.

## What changed so it is caught next time

The workflow regression tests require the knowledge job and its test command. They reject configurations that make the job depend on backend work, skip the test or suppress its failure.
