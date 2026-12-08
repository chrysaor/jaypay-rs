# The first release candidate could not push its images

## What happened

The release workflow of `release/0.10.0` scanned the images and then failed in `make push` with `denied: permission_denied: write_package` for `ghcr.io/chrysaor/jaypay-banking-service`. The packages of the Java version were then deleted to free the names, and the next run failed earlier, in the backend tests: `java_schema` of banking-service could not pull `ghcr.io/chrysaor/jaypay-banking-service:v0.9.0`. The merge of the release and its tag were tied to the checks and did not run either time.

## Cause

This repository pushed its images to the package names of the Java version. A package on ghcr.io belongs to the repository that first pushed it, and the token of a workflow of another repository cannot write to it.

The deletion broke the tests because seven services have tests that run the Java image of `v0.9.0`, pulled from those same packages.

## Why the checks missed it

- No pull request pushes an image. Only the release workflow does, and 0.10.0 is the first release of this repository.
- Before the packages were deleted, the search for references to them in this repository ended with a shell error and no result, and was not run again. The tests passed on the machine that ran them, because it still held the Java images.

## Fix

The Rust images are published as `ghcr.io/chrysaor/jaypay-rs-<name>`, see [decision 0018](../decisions/archive/0001-0050/0018-rust-images-are-published-as-jaypay-rs.md). The packages of the Java version were restored within the time GitHub keeps a deleted package.

## What changed so it is caught next time

Nothing new catches a missing permission before the first push. The names are now this repository's own, so no other repository's package stands in the way. A search that ends with an error is a search that did not run, and is repeated before anything is deleted.
