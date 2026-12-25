# 0247. A release is the list of digests its tag names

## Release

0.23.0 (unreleased)

## Status

open

## Context

Nothing outside the registry said which images a version was. A tag gave `vX.Y.Z` to whatever the tag of the candidate named at that moment, and a tag in the registry can be written again. The owner confirmed a commit and not the images. The GitHub Release held no file, and a run that stopped halfway passed the next time because a release of that name existed. `make promote-prod` copied what `dev` ran, released or not ([#945](https://github.com/chrysaor/jaypay-rs/issues/945)).

## Options

- Keep the digests in the log of the run and in the registry.
- Turn on immutable releases of GitHub without a file. That locks the Git tag and says nothing about the images.
- Attach a list of the digests to the release and lock the two together.

The owner can approve the list by its hash in the message of the tag, by a protected environment of GitHub, or in the conversation alone.

## Decision

- The candidate run writes `release-manifest.json` with the version, the commit, the run, and the digest of every image, platform and chart. It keeps the file for 90 days and prints its SHA-256.
- The tag is annotated and its message holds that SHA-256. The tag run fetches the file of the candidate run and stops when the two differ.
- Before it writes anything, the tag run checks the provenance of every image, both lists of contents of every platform, and that no image has the version at another digest.
- It then gives the version to the digests, makes the GitHub Release as a draft, attaches the list and publishes last. A run that stopped is finished by the next one.
- `prod` takes only a version whose release is immutable and whose list names the digests that `dev` runs. The owner decided this on 2026-12-25.
- The owner turns on immutable releases before 0.23.0, once the publication was rehearsed in a repository that can be thrown away. When that is not done in time, 0.23.0 is released without it, and `prod` does not take it.

## What we gave up

A protected environment would ask on GitHub, but the agents use the account of the owner, so it would stop nobody. A published release cannot be corrected, and its tag name cannot be used again even after the release is deleted. A candidate older than 90 days has to be built again. GitHub does not promise anything about the tags of the registry, so one can still be moved. The list shows it, and the environments pin digests. Releases up to 0.22.0 have no list and cannot go to `prod`.

## When to decide again

When an agent gets an account of its own, when the registry can lock a tag, or when a version has to reach `prod` before it is released.

## Links

- [#945](https://github.com/chrysaor/jaypay-rs/issues/945)
- [0246](0246-release-flow-with-one-main-branch.md)
- [The runbook](../runbooks/release-flow.md)
- [Immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases)
