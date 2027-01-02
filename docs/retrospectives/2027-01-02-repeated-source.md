# Two replies from one source could clear an alert

## What happened

At `a9e9709b`, an offline test opened an alert with two sources. One source went missing. Two clear replies from the other source ended the episode. In a second test an unconfigured source could open an episode. No running service used the library.

## Cause

The collector contract required one result per authorized source. The library received only states and could check only their count. The caller in the test passed replies in arrival order.

## Fix

Carry the configured slot with each reply. Require every expected slot exactly once for clearance. Preserve firing evidence from known slots during a gap. Ignore the state of an unconfigured slot.

## Why the checks missed it

The round tests varied counts and states. Neither input represented the source.

## What changed so it is caught next time

The [coverage tests](../../backend/libs/alert-observations/tests/coverage.rs) repeat one source, substitute an unconfigured source and reverse a valid pair. The collector still has to authenticate each source and assign its slot from the inventory.
