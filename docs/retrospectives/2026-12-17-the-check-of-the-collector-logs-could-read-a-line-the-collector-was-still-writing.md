# The check of the Collector logs could read a line the Collector was still writing

## What happened

On 2026-12-17, while [#704](https://github.com/chrysaor/jaypay-rs/issues/704) moved the OpenTelemetry Collector to 0.167.0 and its batching from the batch processor to the sending queue of the ClickHouse exporter, `make verify-selftest` failed two cases of the step `charts`: the clean copy and the copy without the labels of the components. `scripts/verify/check-collector-logs.py` stopped on `json.decoder.JSONDecodeError: Unterminated string`. `make verify STEPS=charts` passed on its own. The race had been on `develop` since the check was written, and had not failed before.

## Cause

The check runs the Collector with a file exporter that writes one JSON line for each export to `out/records.json`, and polls the file every half second until it holds every record it waits for. It parsed every line it read, so a read that came while the Collector was in the middle of writing a line parsed half of it. With the batch processor, the Collector wrote a few large exports two seconds apart, and the window rarely met a poll. Without it, the file exporter writes each export as it comes, and a poll met a line being written.

## Fix

`received` parses only the lines that end with a newline. The line still being written is read at the next poll, and the last read, after the Collector has stopped, sees every line. `make verify STEPS=charts` passed three runs after the change, and `make verify-selftest` passed its 151 cases.

## Why the checks missed it

A failure needs a poll to land inside a write, which the batch processor made rare. Every run of the check before #704 used the batch processor.

## What changed so it is caught next time

A check that polls a file another process appends to reads only the lines that are complete.

## What an operator does with a cluster that ran the code

Nothing. It is a check of `make verify` and runs on no cluster.
