# 0134. The architecture is eight views of five sections, in three languages

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

What the system looks like was spread over `docs/architecture.md`, `docs/services.md`, `deploy/README.md`, `SECURITY.md` and the runbooks. No document answered, for one concern, what exists, what is missing and how it came to be. [#513](https://github.com/chrysaor/jaypay-rs/issues/513) names the change. The owner asked for a fixed set of documents that show the state and how it changes, chose eight views that are kept current over a new set for each release, and brought a review of the plan that approved the eight and asked for five sections, five states and an index in three groups.

Every document of this repository is in English, and the `english` step of the gate fails on Hangul. The owner asked for this one folder in English, Korean and Japanese.

## Options

For the documents:

1. One document after arc42, with its twelve sections.
2. A view for each concern, a fixed number of them, each with the same sections.
3. A new set of documents for each release.

For the languages:

1. English alone, with a summary in Korean when it is asked for, as the review proposed.
2. Three languages in the folder, with the English file as the original and a check that ties the three together.

## Decision

Option 2 for both.

- `docs/architecture/` holds `README.md` and eight views: `system.md`, `data-and-events.md`, `devops.md`, `infrastructure.md`, `operations.md`, `security.md`, `quality.md` and `risks.md`. A new subject goes into one of the eight.
- A view has five sections: Current Architecture, Assessment, Target Architecture, Architecture Evolution and Next Steps. The assessment gives each capability one of five states, Not Implemented, Planned, Partial, Implemented or Verified, and Verified names a test, a measurement or a check and its scope.
- A view is an entry. It links to the document that holds the detail and does not repeat it. `docs/architecture.md` stays as `docs/system-reference.md`, because its 265 lines of reference do not fit an entry.
- The history of a view starts at 0.10.0 and holds what a decision record or the changelog shows. The tag of a release is the snapshot of the views of that release.
- `ko/` and `ja/` hold a translation of each of the nine files. The English file is the original, and it is right when they differ. The names of the states stay in English in every language.
- `scripts/verify/architecture_views.py`, in the `docs` step, fails when a file, a section or a translation is missing, when the folder holds another document, when a link leads nowhere, and when a translation names other states or links to other files than the English view.
- The `english` step leaves out `docs/architecture/ko/`. Japanese text never failed it, because it looks for Hangul alone.
- A PR that changes what a view describes changes the view and both translations. The pull request template asks which views a PR touches.
- What an environment runs and the history of its deployments stay in the private environments repository, and no value of a private repository is copied here.

## What we gave up

- Every change of a view is written three times.
- The check compares files, sections, states and links. It cannot tell whether a translation says what the original says, so a translation can be wrong and pass.
- The rule of one language now has an exception, and a reader of Korean or Japanese may read a translation that is behind the original within one PR's review.
- The reference of the system is a ninth document next to the folder, not inside a view.
- Nothing checks that a PR ticked the right views. The template asks, and the review answers.

## When to decide again

- When a translation is found wrong more than once: a second reader or fewer languages.
- When a subject fits none of the eight views.
- When another folder needs a translation: the exception is one folder today.

## Links

- [#513](https://github.com/chrysaor/jaypay-rs/issues/513)
- [docs/architecture/README.md](../architecture/README.md)
