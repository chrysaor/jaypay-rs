# 0246. Release Flow with one main branch

## Release

0.23.0 (unreleased)

## Status

open

## Context

The repository kept two long-lived branches. A release went from `develop` through `release/X.Y.Z` into `master` and back into `develop`, and a fix was missing from the next release when the way back was left out. The default branch was `master`, so GitHub showed, scheduled and closed issues for the code of the last release ([#945](https://github.com/chrysaor/jaypay-rs/issues/945)). A tag published the second parent of a merge into `master`.

## Options

- Keep Git Flow with `develop` and `master`.
- One `main` branch, and a release branch for each version that is never merged back.

For a fix in a release branch, a direct push by the operator or a pull request.

## Decision

The owner chose Release Flow on 2026-12-24. `develop` becomes `main`, and `master` is kept read-only until one release and one backport went the new way.

- Every pull request goes into `main`. The one exception is a backport into `release/X.Y.Z`: the fix is merged into `main` first and then picked, with its own review and checks.
- The tag is on the tip of the release branch. `release_candidate.py` compares the two, and the tag gives its name to the images of that candidate.
- An image counts only when `release.yml` signed it on that release branch at that commit. The tag, `make deploy-dev` and `make promote-prod` ask the same.
- A backport holds no migration. The owner decided this on 2026-12-25.
- A release branch is compared with the newest release below its version, so an older version can be corrected after a newer one is out.
- The daily scan covers the images that `main` runs and those that only the newest release runs, because a schedule now starts on `main` and no longer on released code.

## What we gave up

The merge into `master` was a second place where the owner confirmed. Now the tag is the only one. The agents use the account of the owner, so GitHub cannot tell them apart and the confirmation stays in the conversation. The records of a release reach `main` by hand. A commit of a release is not in the history of `main`, so the release branch or the tag has to stay. A fix that needs a migration waits for the next version from `main`.

## When to decide again

When two versions are maintained at once, when an agent gets an account of its own, or when a tag is made without a person.

## Links

- [#945](https://github.com/chrysaor/jaypay-rs/issues/945)
- [The runbook](../runbooks/release-flow.md)
- [How Microsoft develops with DevOps](https://learn.microsoft.com/en-us/devops/develop/how-microsoft-develops-devops)
- [0154](archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md)
