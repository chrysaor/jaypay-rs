# Empty BuildKit locks can block a Smoke cache export

## What happened

The [first trial](https://github.com/chrysaor/jaypay-rs/actions/runs/52487127720) passed Smoke but rejected an extra file before upload. The log did not name it. The trial stopped without a measurement of reuse.

## Cause

Twelve empty files from the local BuildKit ingest-locks directory reproduced the same rejection in a test cache. The lock files belong to the writer. The reader expects only the files of the cache. We cannot tell which extra files the hosted runner had.

## Fix

After BuildKit finishes, the exporter moves the directory outside the upload path only if every entry is an empty regular file with one link and a name of 64 lowercase hexadecimal digits. The same checks on the remaining files still run on export and import.

## Why the checks missed it

The test built the cache from a manifest and its blobs. It never ran a writer that left locks behind.

## What changed so it is caught next time

A test adds empty locks, checks that import refuses them and verifies the exact set of files left for upload. Other tests cover unexpected names, links, directories and nonempty files.
