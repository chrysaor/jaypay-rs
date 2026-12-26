# An unreadable image report could hide a failed scan

## What happened

A synthetic scanner returned exit code zero and an empty JSON object. The image received a result with no errors and no blocking findings. In a second rehearsal, a truncated response stopped the batch before it wrote the counts for other images. No live incident was observed.

## Cause

The scanner adapter treated any JSON object as an image report. The evaluator allows an absent results list because Trivy can omit empty lists. A JSON decoding failure escaped the loop entirely.

## Fix

Check the image report before evaluating findings. Record an unavailable scanner or invalid report as a failed scan of that image. Continue the batch and preserve its failure status. Keep raw scanner output out of error messages.

## Why the checks missed it

The evaluator tests covered a failed scan represented by a missing report. They bypassed the code that turns a scanner process result into that report.

## What changed so it is caught next time

Run the command with simulated process replies. Check a valid empty image report, an empty object, malformed replies and a batch with both a finding and a scan failure. Keep exception expiry independent of scanner availability.
