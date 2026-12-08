# 0018. The Rust images are published as jaypay-rs-<name>, and the Java images keep jaypay-<name>

## Release

0.10.0

## Status

accepted

## Context

The Java version published its images as `ghcr.io/chrysaor/jaypay-<name>`, and those packages belong to its repository. This repository pushed to the same names, so the first release candidate of 0.10.0 failed with `denied: permission_denied: write_package`, see [#79](https://github.com/chrysaor/jaypay-rs/issues/79). The `java_schema` and `java_parity` tests of seven services pull the Java images of `v0.9.0` from those packages.

## Options

- Keep the names and give this repository write access to each package of the Java version.
- Publish the Rust images under new names.
- Delete the packages of the Java version, so the first push of this repository creates them again as its own.

## Decision

- The owner first chose to delete the packages, on 2026-12-02, and they were deleted. The tests that pull the Java images then failed in CI.
- The owner then chose new names on the same day and had the packages restored. The owner's reason: how the services were moved from Java is still needed.
- `make push`, `make manifest`, `make promote`, the promotion to staging and production and the two charts name an image `<registry>/jaypay-rs-<name>`. The local cluster runs `localhost/jaypay-rs-<name>:working-tree`.
- The packages `ghcr.io/chrysaor/jaypay-<name>` stay as the Java version left them. The tests keep pulling `v0.9.0` from them by digest.

## What we gave up

- The image of a service has a different name before and after 0.10.0, so a deployment of the Java version changes the image name when it moves to the Rust version, not only the tag.
- The tests of this repository keep depending on packages of the frozen Java repository.

## When to decide again

When the tests against the Java images are removed, or when the Java repository is archived or deleted.

## Links

- Issue [#79](https://github.com/chrysaor/jaypay-rs/issues/79)
- Retrospective [The first release candidate could not push its images](../../../retrospectives/2026-12-02-first-release-candidate-could-not-push-its-images.md)
