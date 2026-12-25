# One list of exceptions judged two versions of an image

## What happened

The daily scan of the third-party images began to cover those that only the newest release runs, [#945](https://github.com/chrysaor/jaypay-rs/issues/945). The first update of such an image, Vault 2.2.2 to 2.2.3, could not pass, [#855](https://github.com/chrysaor/jaypay-rs/issues/855). With the exceptions of Vault the scan failed on 2.2.3, which needs none of them. Without them the daily scan would have failed on 2.2.2, which 0.22.0 still runs.

## Cause

Both versions were judged with `image-exceptions.json` of `main`. An exception names an image without its tag, and an exception that an image does not need fails the scan.

## Fix

An image that only the release runs is judged with the exceptions of that release. An exception that such an image does not need is not reported, because the file of a release cannot be changed any more.

## Why the checks missed it

When the scan was extended, `main` and the release ran the same images, so its second list was empty and no run judged two versions of one image.

## What changed so it is caught next time

A test scans two versions of one image with two files of exceptions, and fails when either image is judged with the file of the other.
