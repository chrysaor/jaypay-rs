# Release Flow

Which branch a change goes through, how a release is made from it, and what to do when one goes wrong. Decision [0246](../decisions/archive/0.23.0/0246-release-flow-with-one-main-branch.md) says why.

`main` is the one long-lived branch and the default branch. It can always be released, so an unfinished feature is merged turned off. A release branch is cut for one version and is never merged back.

## Branches

| Work | Starts from | Goes to |
| --- | --- | --- |
| A feature, a document, a fix | `main` | `feature/<issue>-<short-name>`, a pull request into `main` |
| An urgent fix | `main` | `hotfix/<issue>-<short-name>`, a pull request into `main` |
| A release candidate | `main`, or the tag of the release it corrects | `release/X.Y.Z`, pushed once |
| A fix for a candidate | the tip of `release/X.Y.Z` | `backport/X.Y.Z-<issue>`, a pull request into `release/X.Y.Z` |
| The records of a release | `main` | a pull request into `main` |

- Only a backport goes into a release branch, and only through a pull request. The name of its branch does not start with `release/`, because each push to such a branch builds a candidate.
- `main` stays open for other work while a release is checked.

## Check the external images

Run `make scan-third-party-images` on a clean checkout of the proposed commit. Leave `THIRD_PARTY_IMAGES` unset so the scan covers every external image in Compose and the charts on the default platform (`linux/amd64`). A PR checks only added or changed images. A new finding in an unchanged image can otherwise cost another candidate build.

If the scan fails, hold the push or backport merge and follow [Image findings](../../SECURITY.md#image-findings). Distinguish an incomplete scan from a finding. Fix a blocked image on `main` first. For an unpublished branch cut from `main`, prepare the release again from the corrected `main`. For an existing remote branch, bring the fix in through the backport. Repeat the full scan if the commit changes or the scan was incomplete. A pass covers this checkout and platform only. Keep both candidate image scans and all release checks.

## Make a release

The owner confirms the tag and the release in the conversation, each time. A green check is no confirmation. The agents work with the account of the owner, so no rule of GitHub can tell them apart from the owner.

1. `make release-branch VERSION=X.Y.Z` starts `release/X.Y.Z` from `origin/main` with one commit, `chore: release X.Y.Z`, that turns Unreleased into `## [X.Y.Z] - <today>`. It stops when the working tree or the index holds uncommitted changes, and when Unreleased is empty.
2. On the branch, drop `(unreleased)` from the decision records of the release and from their rows in `docs/decisions/README.md`. Commit, [check the external images](#check-the-external-images), then push the branch: `git push -u origin release/X.Y.Z`.
3. The push starts CI, Security and Release. Release builds and scans the images on amd64 and arm64, runs the smoke, ZAP and the end-to-end tests on the amd64 images, and publishes the candidate `X.Y.Z-rc.<sha>` once CI and Security passed for the same push, see [Rerun a release](#rerun-a-release). Deploy the candidate and check it.
4. Give the owner the version, the full commit, the run, the open risks and the line `release-manifest sha256:<hash>` from the summary of the Release run, and ask for the tag. The line stands for `release-manifest.json`, the digests of every image and chart of the candidate.
5. Tag the tip of the release branch with that line in the message: `git fetch origin && git tag -a vX.Y.Z -m "vX.Y.Z" -m "release-manifest sha256:<hash>" origin/release/X.Y.Z && git push origin vX.Y.Z`. `release.yml` builds nothing for a tag. It stops before it writes anything when the tag is not on the tip of `release/X.Y.Z`, when its message names no list or another one than the candidate run wrote, when `release.yml` did not sign an image or its lists of contents on that branch at that commit, and when an image has the version at another digest. Then it gives `vX.Y.Z` to the digests of the list, makes the GitHub Release as a draft with the section of `CHANGELOG.md` as its notes, attaches the list and publishes it.
6. Bring the records to `main`, see [After the release](#after-the-release).

## Bring a fix into a candidate

1. Merge the fix into `main` with its own pull request.
2. `git fetch origin && git switch --create backport/X.Y.Z-<issue> origin/release/X.Y.Z`, then `git cherry-pick -x <commit>` of the fix. For a merge commit, pick the commits it merged.
3. Move its line of `CHANGELOG.md` into the section `X.Y.Z`.
4. Open a pull request into `release/X.Y.Z` that says `Part of #<issue>` and names the pull request on `main` and both commits. [Check the external images](#check-the-external-images) on the backport with the current release tip included. Repeat if either tip changes. Merge it once every check passed and the review is answered.
5. The merge builds a new candidate. The checks and the word of the owner for the candidate before do not count for it.

When the pick needs a change of the code to fit, make that change on `main` first.

A backport holds no migration, and the `migrations` step fails when it does. `main` can already hold a migration with a lower number that no release has, and it could not be released after the higher one. Correct the fault without a migration, or in the next version from `main`.

## Correct a published version

A tag is never moved and a version is never published again. When 0.23.0 has a fault, 0.23.1 corrects it.

1. When the fault hurts now, take the deployment back first, see [Deploy, promote and roll back](../../deploy/README.md#deploy-promote-and-roll-back), but never past [the oldest release to go back to](#the-oldest-release-to-go-back-to). When there is no release to take it back to and the fault touches payouts, [stop every payout](payout-stop.md) and go on with the next step.
2. Merge the fix into `main`.
3. Cut the branch from the tag: `git switch --create release/0.23.1 v0.23.0`. Write the section `## [0.23.1] - <today>` of `CHANGELOG.md` by hand, because `make release-branch` starts from `main`. Commit and push to create the target for the backport. This first candidate still lacks the fix. Never promote or tag it. The full external image check runs on the prepared backport in the next step.
4. Bring the fix in as [a backport](#bring-a-fix-into-a-candidate), and go on with step 3 of [the release](#make-a-release).

The `migrations` step compares a release branch and a backport with the newest release below their version, so 0.23.1 passes after 0.24.0 is out.

## The oldest release to go back to

0.23.0 is the oldest release to go back to. A correction such as 0.23.1 can be taken back to 0.23.0. An environment that ran 0.23.0 starts no instance of 0.22.0 or an earlier release again, whether or not it paid a batch yet. Decision [0320](../decisions/archive/0.23.0/0320-an-environment-on-0-23-0-does-not-go-back-to-the-old-payouts.md) says why.

During the rollout of 0.23.0 instances of 0.22.0 still run beside it, so the schema of 0.23.0 works for both. That rollout is done under a stop of every payout, after [the old payouts were ended](old-payouts-before-0-23-0.md). The rollout ends with every instance on 0.23.0. One that fails halfway is finished with a corrected release and not undone.

## After the release

Open one pull request into `main` with the records of the release only. Never merge the release branch.

1. Copy the section `## [X.Y.Z]` of the tag into `CHANGELOG.md`, and remove from Unreleased the lines it holds. Lines that arrived after the cut stay.
2. [Archive the decision records](../decisions/README.md#after-a-release) of the version.
3. Run `make verify STEPS="changelog docs"`.

## Rerun a release

- The candidate job needs one successful push run each of CI and Security for the branch and the commit, with the npm check. After a transient failure, rerun the failed checks first and then the candidate job. When the same commit was pushed twice to the branch, push a new commit.
- The build jobs hand their images on as artifacts that are kept for one day. When one expired, rerun all jobs of the Release workflow.
- A rerun of the tag writes only what is missing. It finishes a draft that an interrupted run left, and passes when the release is published with the same list. It stops when the release holds another file or another list.
- A rerun of the candidate job writes a new list. Take the line for the tag from the newest attempt, and after the tag do not rerun the candidate job: the tag no longer finds the list the owner approved.
- The list of a candidate is kept for 90 days. After that build a new candidate with a new commit.
- A push to a release branch builds nothing once its version is tagged.
- When a candidate is missing or another digest answers, stop. Do not build an image by hand under a release tag.

## Keep and delete branches

Delete a release branch only when its tag exists and the release is published. The tag then keeps the commits. A branch without a tag may go only when no `chartRevision` of the environment repository names one of its commits, because Argo CD reads the charts by that commit.
