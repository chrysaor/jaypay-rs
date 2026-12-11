# 0137. A workflow closes the issue a merged pull request names

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

GitHub closes the issue a pull request names with `Closes #N` only when the pull request goes into the default branch, `master`. Pull requests go into `develop`, so a person closed each issue after the merge, and an issue that was forgotten stayed in the list of open work. The text of a pull request into `develop` is not read again when its commits reach `master`. [#523](https://github.com/chrysaor/jaypay-rs/issues/523) names the change, and the owner chose it on 2026-12-11.

## Options

1. A person closes the issue after each merge, as before.
2. `develop` becomes the default branch, so GitHub closes the issue.
3. An issue closes at the release that holds it, and a label marks it as merged until then.
4. A workflow closes the issue when its pull request is merged into `develop` or a release branch.

## Decision

Option 4.

- Closed means that the code is merged. The milestone and the label `release: X.Y.Z` say which release holds it.
- `.github/workflows/closed-issues.yml` runs when a pull request into `develop` or a release branch is merged. `scripts/verify/closed_issues.py` reads its text, closes each open issue of this repository that `Closes`, `Fixes` or `Resolves` names and says in a comment which pull request closed it.
- `Part of #N` closes nothing, so an issue that takes several pull requests stays open until the last one.
- The workflow checks out the base of the pull request, so it runs no code of the pull request, and its token writes issues and nothing else.

Option 2 was refused because the first page of the repository would show code that is not released.

## What we gave up

- An open issue no longer tells that a change is not released. The milestone tells it.
- A pull request from a fork closes nothing, because its token does not write.
- A word in a code span or a code block is not read, and neither is a keyword in a commit message.

## When to decide again

- When closed has to mean released, for a reader outside the repository.
- When pull requests go into `master` directly.

## Links

- [#523](https://github.com/chrysaor/jaypay-rs/issues/523)
