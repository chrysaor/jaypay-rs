# 0153. CI caches the Cargo build and runs the backend tests in four jobs

## Release

0.20.0

## Status

accepted

## Context

Decision [0105](../0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) split the backend tests into three jobs. In [#606](https://github.com/chrysaor/jaypay-rs/issues/606) the owner found that a pull request waited more than 20 minutes for them. On `develop` the part `rest` took 14 minutes, about 6 of them building the workspace from nothing, which every part does because CI kept no Cargo cache, and about 8 running its tests, of which money-service took 246 seconds and jaypay-common 142.

## Options

1. Cache the Cargo registry and the build in each part.
2. Split `rest` into more parts.
3. Run the test binaries of a part at once with cargo-nextest.

The owner chose 1 and 2 together. 3 starts the PostgreSQL and Kafka containers of many binaries at once on one runner, which risks failures that come from the runner and not from the code.

## Decision

- Every job of `backend-tests` runs `Swatinem/rust-cache`, pinned to the commit of v2.9.3, on `backend/` with the part as its key. Only a run on `develop` saves the cache, and a pull request restores the cache of `develop`.
- zizmor reports the cache as open to cache poisoning, because `ci.yml` also runs on a push to `master` and to a release branch. `.github/zizmor.yml` ignores that audit for `ci.yml`: no job of `ci.yml` publishes anything, `release.yml` builds and publishes the images without it, and only a run on `develop`, of code that a pull request merged, writes the cache.
- money-service gets a part of its own, `money`, and `rest` excludes it. `scripts/verify/ci_workflow.py` still checks that every package runs in exactly one part.

## What we gave up

- The cache holds the dependencies as `develop` last built them. A pull request that changes `backend/Cargo.lock` builds what changed, and a cache that is wrong would show as a build that passes in CI and fails from nothing, which a run without the cache shows.
- A fourth part builds the workspace once more, so the minutes of the runners grow with the cache missing.
- zizmor no longer reports cache poisoning anywhere in `ci.yml`, so a later job of `ci.yml` that publishes something has to be checked by hand.
- A third-party action reads the build. It is pinned to a commit, and Dependabot updates it like the other actions.

## When to decide again

- When a job of `ci.yml` publishes an image, a package or a release.
- When a part takes much longer than the others again, or the cache of the repository goes past the limit of GitHub and the parts evict each other.

## Links

- [#606](https://github.com/chrysaor/jaypay-rs/issues/606)
- [0105](../0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md)
