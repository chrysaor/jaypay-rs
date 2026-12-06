# The java_schema tests called nginx before it listened

## What happened

A full `make verify` of a branch that does not change the test failed on 2026-12-07 in banking-service. `the_java_service_starts_on_the_schema_rust_0_10_0_left_and_reads_what_rust_wrote` got 503 `MEMBERSHIP_NOT_CONFIRMED` where it expects 200. Three runs of the test alone passed.

## Cause

The `java_schema` tests of banking-service, membership-service and money-service start an nginx container in the place of another service and waited for the line `ready for start up` on stdout. The entrypoint script of the image prints that line and starts nginx after it. The log of a container shows nginx starting its worker processes 5 ms after that line on an idle host. The failing test is the one that calls nginx first, right after the container starts, so its call can arrive before nginx listens, and banking-service answers that the member could not be checked.

## Fix

The three tests wait for `start worker processes` on stderr, which nginx prints after it listens.

The fault was reproduced first: a container of the same image with 2% of a CPU, asked right after `ready for start up`, refused 4 of 4 requests. Asked after `start worker processes`, it answered 4 of 4 with 200.

## Why the checks missed it

The time between the two lines is a few milliseconds, and the test needs a container start and a request of its own before it calls nginx. On an idle host the call always came later. A full `make verify` runs the tests of every service at once and slowed the container down enough.

## What changed so it is caught next time

A search of the tests for `ready for start up` found these three and no other. No other test waits for a line of an entrypoint script.

## What an operator does with a cluster that ran the code

Nothing. Only tests changed.
