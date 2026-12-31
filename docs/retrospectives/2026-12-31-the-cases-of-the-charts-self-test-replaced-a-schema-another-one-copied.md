# The cases of the charts self-test replaced a schema another one copied

## What happened

The self-test failed on `main` at `c8ed2d18` in one case for charts. The commit changed no chart, and the commits before and after it passed. `cp` had skipped a schema of Kubernetes because it was replaced while it was copied, and the step ended there.

## Cause

The cases run at the same time and share one cache of the schemas. A run copied the cache, validated with its copy and moved every schema of the copy back with `mv -f`, also those that were in the cache before. So each run replaced every file of the cache, and a run that was copying one at that moment failed.

## Fix

A schema that is in the cache is left alone. A new one is linked into it, which takes effect at once and fails when another run was first.

## Why the checks missed it

The cache came with [#951](https://github.com/chrysaor/jaypay-rs/issues/951), which was checked for a run that finds the schemas and one that does not, and not for two at a time. The self-test runs its cases together, but the two have to meet within the copy of one file.

## What changed so it is caught next time

The part that keeps the schemas is a script of its own, and its tests hold that a file that is kept stays the same file and that the next attempt of a run can copy the cache.
