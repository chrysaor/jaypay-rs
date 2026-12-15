# 0167. The memory check of PostgreSQL in the smoke leaves out the cache of its files

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

`make smoke` and `make k8s-smoke` fail when PostgreSQL uses more than 80% of its memory limit. They read the cgroup of the container and counted `memory.current` without `inactive_file`. On 2026-12-12 the smoke failed with `PostgreSQL uses 81% of its memory limit` on a stack whose volumes hold weeks of data, [#547](https://github.com/chrysaor/jaypay-rs/issues/547), and CI, which starts on empty volumes, never did.

The cgroup counts the pages of the files PostgreSQL read. A page read twice moves from `inactive_file` to `active_file`, so on a volume with weeks of data the cache of the tables the smoke and the background runs read grows into the count, although the kernel takes it back before it swaps or kills anything. The shared buffers of PostgreSQL are shared memory, which the cgroup counts on the anonymous lists, not as `active_file` or `inactive_file`.

## Options

1. Count `memory.current` without `active_file` and `inactive_file`: the memory of the processes and the shared buffers, which the kernel cannot take back without swapping.
2. Keep the check as it was and accept that it fails on a volume that is not empty.
3. Skip the check when the volume is not empty.

2 fails a smoke for a cache that does no harm. 3 leaves a stack with data, the case closest to production, unchecked.

## Decision

- The check counts `memory.current - active_file - inactive_file` against `memory.max` and fails above 80%, the same on an empty volume and on a full one.
- The smoke prints the share of the limit the cache of the files takes beside it, so a log says how full the cache was.

## What we gave up

- A cache that keeps the working set of the tables is not checked. A PostgreSQL that reads from the disk again because its cache is too small is slower, and no check of the smoke says so.

## When to decide again

When PostgreSQL gets settings of its own for the shared buffers or the memory of a query, or a stack is killed or swaps while the check passes.

## Links

- [#547](https://github.com/chrysaor/jaypay-rs/issues/547)
