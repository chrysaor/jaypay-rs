# 0188. Release candidates use the gate of the same push

## Release

0.24.0

## Status

open

## Context

On the [0.20.0 release run](https://github.com/chrysaor/jaypay-rs/actions/runs/49965848801) the smoke job built amd64 images and the release built them again. Running the entire gate again on amd64 took 54 minutes and 30 seconds. CI and Security already split those checks across jobs.

## Options

- Run the gate and build the images again on the release runner.
- Check the results for the same push and exercise the images on the amd64 builder.

## Decision

The two native runners build and scan in parallel. The amd64 runner runs the shared stack checks before pushing its platform tag. The candidate job checks the CI and Security push runs for the same branch and full commit before publishing manifests and charts. Multiple push runs of either workflow for that pair block publication because their secret scan ranges may differ. Security owns the npm step. The check runs again on a candidate retry.

## What we gave up

Publication depends on the Actions API and waits for both workflows. A failed gate can leave platform tags in the registry. A platform tag alone cannot be promoted. The release build uses the runner's local layer cache. A shared registry cache still needs a measured benefit and a trusted writer.

## When to decide again

Review the required jobs when CI or Security changes, or when the time to a candidate stays above the target.

## Links

- [#396](https://github.com/chrysaor/jaypay-rs/issues/396)
- [0153](archive/0.20.0/0153-ci-caches-the-cargo-build-and-runs-the-backend-tests-in-four-jobs.md)
