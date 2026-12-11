# 0132. Security notices go to two channels and hold counts and links

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

The images this repository builds were scanned when a release was built and never again. When a scheduled scan failed, the only notice was the mail of GitHub for a failed workflow, and a new alert was seen only by opening the Security tab. [#491](https://github.com/chrysaor/jaypay-rs/issues/491) names the change. The owner approved it on 2026-12-11, chose Discord, and stored the two webhooks as secrets.

The repository is public, and so is every issue and every log of a run.

## Options

1. One channel that receives every alert as it appears.
2. Two channels: one for what needs an action at once, one for a daily digest that sends only what changed.

## Decision

Option 2, as the issue names it.

- `images.yml` gains the job `released`, which scans the images of the newest tag `v*` from the registry with the rules of `image_scan.py`. An exception written for `jaypay/<name>` holds for `ghcr.io/chrysaor/jaypay-rs-<name>`. The registry is private, so the job hands Trivy the token of the workflow.
- A failed scan of `images.yml` on a schedule or by hand, a failed image scan of `release.yml` and a failed weekly run of `security.yml` send one message to `SECURITY_ALERTS_WEBHOOK_URL` and open an issue with the label `security`, unless an open issue has the same title.
- `security-digest.yml` runs each day after the image scan. It reads the open alerts of code scanning and Dependabot and sends to `SECURITY_DIGEST_WEBHOOK_URL` what is new since the last digest that succeeded, what is close to its limit and what passed it. A new CRITICAL alert with a fix also goes to the alerts channel and opens an issue.
- The limits are 7 days for CRITICAL with a fix, 30 for HIGH with a fix, and 30 and 90 without a fix, which are the days `image_scan.py` allows.
- Nothing is stored between two runs. What is new is what was created after the start of the last run that succeeded, read from the API, so a run that failed is covered by the next. A limit is reported on the run in whose span it falls, and every 7 days after it.
- A message holds counts, the names of images and jobs, and links. The same holds for the issue.
- Without a webhook nothing is sent and the issue is still opened. A channel that refuses fails the run.

## What we gave up

- An alert reaches the channel with the next digest, up to a day after it appears. GitHub mails the owner at once.
- The token of a workflow cannot read the alerts of secret scanning, as the documentation of GitHub says. They are counted only with a token of the owner in `SECURITY_SECRET_ALERTS_TOKEN`. Without it the mail of GitHub is the only notice of a secret.
- `vulnerability-alerts: read` is the permission the documentation of GitHub names for the alerts of Dependabot. actionlint 1.7.12 does not know it, so `.github/actionlint.yaml` ignores that one message for `security-digest.yml`.
- A schedule that never ran is not reported as late: the digest names a schedule only once it has a run.
- GitHub runs a schedule from the default branch alone, so the digest and the scan of the released images start with the release that brings them to `master`.
- The scan of a release sends a message for each of the two platforms that fails.

## When to decide again

- When the digest is read by more people than the owner: a message may then need less, or a private channel more.
- When GitHub lets the token of a workflow read the alerts of secret scanning.

## Links

- [#491](https://github.com/chrysaor/jaypay-rs/issues/491)
- [0130](0130-the-security-jobs-run-by-what-changed-behind-one-gate.md)
