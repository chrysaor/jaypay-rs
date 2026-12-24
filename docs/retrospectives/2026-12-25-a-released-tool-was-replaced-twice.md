# A released tool was replaced under the same name twice

## What happened

The step `models` downloads `tla2tools.jar` of TLA+ 1.8.0 and compares it with a pinned SHA-256. On 2026-12-24 at 01:04 UTC the project replaced the file and every pull request failed, [#936](https://github.com/chrysaor/jaypay-rs/issues/936). The pin was moved to the new file. At 19:22 UTC of the same day the file was replaced again, and the step failed again.

## Cause

The first fix took 1.8.0 for a finished release. The project still builds that release from its branch `master` and uploads the result under the same tag and name.

## Fix

The step uses 1.7.4, whose file has not changed since 2024-08-08. Every model gives the same verdict on it, and each case that passes finds the same number of distinct states.

## Why the checks missed it

The checksum did its work: it refused a file nobody here had seen. Nothing asked whether the file of a pinned version can change, and the first fix looked at the new checksum and not at the dates of the uploads.

## What changed so it is caught next time

The self-test already fails the step on a wrong checksum. Before a new version of a downloaded tool is pinned, compare the date its file was uploaded with the date of its release. A file that is newer than its release is replaced in place and cannot be pinned.
