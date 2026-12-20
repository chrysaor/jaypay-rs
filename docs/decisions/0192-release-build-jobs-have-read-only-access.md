# 0192. Release build jobs have read-only access

## Release

0.21.0

## Status

open

## Context

The release jobs that build images run third-party code with permission to write packages. Those jobs also have permission to open issues for scan failures.

## Options

- Keep the build and single-platform push in the same job.
- Transfer the checked images to jobs with registry write permission and report scan failures in a separate job.

## Decision

Use read-only build jobs. Capture the image IDs and platform before the scan and check them again when saving the images and after loading them on the publishing runners. Download the specific artifacts from the same workflow run and reject a digest mismatch. The reporting job reads the scan result as data and uses a list of known image names and numeric counts. The candidate still checks CI and Security for the same push before publishing image manifests and charts.

## What we gave up

Uploading and downloading images adds storage and transfer time to a release. Artifacts expire after one day. Rerunning all Release jobs creates fresh archives.

## When to decide again

Review the transfer if it prevents the release from meeting its delivery target.

## Links

- [#20](https://github.com/chrysaor/jaypay-rs/issues/20)
