# A merge left its conflict markers in a document

## What happened

While `develop` was merged into the branch of [#970](https://github.com/chrysaor/jaypay-rs/pull/970) on 2026-12-24, a conflict in `CHANGELOG.md` and one in `docs/decisions/README.md` came up. Only the first was resolved. The commit held the markers of the second, and it was pushed. The checks passed it and the review did not name it. It was found while the next branch was built on it, before the merge into `develop`.

## Cause

`git add` marks a file as resolved whatever it holds. The list of the files in conflict was not read again before the commit.

## Fix

The markers were taken out on the same branch before the merge.

## Why the checks missed it

A marker in Rust, YAML or a script breaks a step that reads the file. In Markdown it is text, and no step looked for it.

## What changed so it is caught next time

The step `docs` runs `scripts/verify/check-conflict-markers.py`, which fails on a line that begins with seven `<`, `|` or `>` in any file of the repository. The self-test plants each of them. A line of seven `=` is left out, because it is also an underlined title in Markdown.
