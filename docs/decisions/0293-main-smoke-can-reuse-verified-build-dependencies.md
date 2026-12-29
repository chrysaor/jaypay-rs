# 0293. Main Smoke can reuse verified build dependencies

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

One isolated amd64 comparison saved 273 seconds on image building, including download and validation. Creating the seed took 380 seconds. Both jobs passed image scanning, Smoke, ZAP and E2E, and all eleven backend executables and their runtime configurations matched. This was one pair of jobs. It measured neither reuse across runs nor the time to publish a release candidate.

## Decision

Add an experiment for native amd64 Smoke on the first attempt of a push to `main`. The repository variable `SMOKE_DEPENDENCY_CACHE` defaults to off. Set it to the UTC start time in Unix seconds for one trial. The runner admits new jobs for 23 hours and reserves the final hour for the job timeout. A missing, malformed, future or expired start leaves the normal build in place. Remove the variable to stop new trials early. Only successful runs of that workflow in the repository can supply artifacts. Check the producer, commit ancestry, expiration, digest, build inputs and layer contents. Use only dependency layers from the previous 24 hours. Each run compiles its current workspace and runs the existing tests.

On a cache miss, use a fresh builder. After a successful cold run, export only the dependency stage from that builder. Unknown tool versions skip reuse and export. Compilation and test failures still fail the run. The release workflow, release platforms and pull request checks keep their existing paths.

## Tradeoffs

Reusing the cold builder avoids a separate seed job. Inspection, transfer and artifact storage still have costs. Concurrent misses can repeat work. They proceed independently so neither waits for a cache upload.

## When to decide again

Review the default-off experiment before enabling it. Measure cache hits, export and transfer overhead, runner time and binary equivalence before considering reuse in release builds.

## Links

- [#396](https://github.com/chrysaor/jaypay-rs/issues/396)
- [Isolated amd64 comparison](https://github.com/chrysaor/jaypay-rs/actions/runs/52416517768)
