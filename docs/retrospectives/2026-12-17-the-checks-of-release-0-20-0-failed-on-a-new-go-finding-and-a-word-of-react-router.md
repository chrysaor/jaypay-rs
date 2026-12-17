# The checks of release 0.20.0 failed on a new Go finding and a word of react-router

## What happened

On 2026-12-17 the pull request of release 0.20.0, [#721](https://github.com/chrysaor/jaypay-rs/pull/721), failed two checks. `scan` blocked CVE-2026-97050 in the Go binaries of Argo CD, Kyverno and kyvernopre, and the scan of every image found it in ten images. The smoke of `release.yml` failed in `make zap`: the baseline of the web site reported rule 10027, Suspicious Comments, which it does not accept for that site. Nothing was released, and no image was published under 0.20.0.

## Cause

The vulnerability database of 2026-12-17 01:08 UTC added CVE-2026-97050, fixed in Go 1.27.5, an hour after [#704](https://github.com/chrysaor/jaypay-rs/issues/704) had scanned every image and accepted the other five Go findings of the same images. The local scan of #704 used the database of 2026-12-16 19:08 UTC, which Trivy keeps in the volume `jaypay-trivy-cache` until its next update a day later, so it could not see the finding.

The web site reads search parameters since 0.20.0, so its bundle holds the error message of react-router that names `RouterProvider` from `react-router`. ZAP matches the word FROM in it, the same match that `zap-baseline.json` already accepted for the admin console, the settlement site and the shop.

## Fix

[#722](https://github.com/chrysaor/jaypay-rs/issues/722) adds CVE-2026-97050 of stdlib to the ten exceptions of #704, until the same 2027-01-31, and accepts rule 10027 for the web site with the reason it has for the other three. Every image scans with no blocking finding on the database of 2026-12-17 01:08 UTC.

## Why the checks missed it

The ZAP baseline runs in the smoke, which runs on a release branch and not on a pull request into `develop`, so the change to the web site passed its pull request. The scan of #704 ran on a database six hours older than the one of the release.

## What changed so it is caught next time

A scan that decides which findings to accept runs on a database downloaded the same day: when `trivy version` shows an `UpdatedAt` older than the newest database, it is fetched into a fresh cache first.

## What an operator does with a cluster that ran the code

Nothing. No release carried the change, and the exceptions change what the scan reports, not what runs.
