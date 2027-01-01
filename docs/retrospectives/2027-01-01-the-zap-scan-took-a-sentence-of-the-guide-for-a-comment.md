# The ZAP scan took a sentence of the developer guide for a comment

## What happened

Smoke failed on `main` from c05e8359 on, and four more merges followed before the failure was read. Every money flow passed. The last step, the ZAP baseline scan, refused rule 10027, Suspicious Comments, on the developer site.

## Cause

The guide of #1222 names the address `http://localhost:8099`. In the minified bundle ZAP reads the `//` of that address as the start of a comment, and the word "query" further along the same line is on its list of suspicious words. The text is part of the page, so it discloses nothing. Rule 10027 was accepted for four other sites and not for this one.

## Fix

`zap-baseline.json` accepts the rule for the developer site at the risk Informational, with this reason. The same rule at a higher risk still fails.

## Why the checks missed it

Smoke and its scan run on a push to `main` and on request, not on a pull request, because they take half an hour.

## What changed so it is caught next time

Nothing new runs. A pull request that changes the text or the bundle of a site is the case for `gh workflow run smoke.yml --ref <branch>` before the merge, and a release is cut only from a commit of `main` whose Smoke passed.
