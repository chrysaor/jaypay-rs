# A service held every request that waited and was killed at its memory limit

## What happened

Under 160 top-ups a second money-service stopped for three to four seconds in some runs. It was then killed by the kernel at its memory limit of 64 MiB, started again, and was killed again, 4 times in one run and 24 in another. The service logged nothing: the line was in the log of the kernel, `Memory cgroup out of memory: Killed process`. After every run the wallets and the ledger agreed, and the top-ups that were recorded ended after the restart.

It showed first on the branch of [#159](https://github.com/chrysaor/jaypay-rs/issues/159), in 6 of 18 runs, and was first taken for a fault of the reader that branch adds. With the reader turned off it happened in 1 of 6 runs.

## Cause

Nothing limited the requests a service held. A request waited up to 3 seconds for one of the 10 connections of the pool before it was answered with 503 `DATABASE_BUSY`. While the database did not move, every request that came in waited: about 500 at once at 160 a second, which took memory from 30 MiB to 54 MiB. The service that started again met the requests that were still coming and the work it had left, and went over the limit again.

What made the database stop for those seconds was not found. A slow flush of the WAL on the virtual disk is a guess.

## Fix

A service works on at most 64 requests at once, `WORK_AT_ONCE`, and refuses a request over that at once with 503 `SERVICE_BUSY` and `Retry-After: 1`, decision [0125](../decisions/archive/0.17.0/0125-a-service-works-on-64-requests-at-once-and-refuses-the-rest.md). Work that outlives its request keeps its place until it ends.

With PostgreSQL paused for 5 seconds under 160 top-ups a second, the build before was killed in 2 of 2 runs, 3 times and once. With the limit it was not killed in 3 of 3 runs, refused about 900 requests in each, and its 99th percentile was 0.5 to 0.6 seconds.

## Why the checks missed it

- No test stopped the database under load. The tests of the pool held its connections and sent one request.
- `make load` raised the rate and never paused a dependency, so the failure needed a stop that came by chance, and one run to look at it took 15 minutes.
- Three guesses were built on before they were measured: that the reader read without a pause, that Kafka stopped, that the virtual machine was out of CPU. Each was measured and was wrong. A fourth, that the reader was the only cause, was reported as found and taken back after the run without the reader.
- The first stack that failed was taken down before its logs were read.

## What changed so it is caught next time

- `libs/common/tests/work_limit.rs`: with every connection held, the requests over the limit are refused within half a second, work that outlived its request keeps its place, a client that went away gives its place and its wait back, the management port answers, and a worker gets a connection while the requests fill the limit.
- The alert `ServiceRefusedWork`.
- The stop is made on purpose now: `docker pause` of PostgreSQL for 5 seconds during a step of `make load`. It is not a part of `make load` yet, [#469](https://github.com/chrysaor/jaypay-rs/issues/469).

## What an operator does with a cluster that ran the code

Nothing. No data was wrong. A service that restarts under load on a build before this one shows the kill in `kubectl describe pod` as `OOMKilled`.
