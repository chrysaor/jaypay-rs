# A log level above INFO dropped the traces of a service

## What happened

A service that ran with `RUST_LOG=warn` sent no spans, so its part of every trace was missing in Grafana, and its log lines carried no trace id. Every environment runs at `INFO`, so no stack showed it. The review of the log levels on 2026-12-03 found it by reading `jaypay_common::observability`. The code is in every release since 0.10.0.

## Cause

`init` put one level filter over the whole subscriber. The filter held for the layer that writes the JSON lines and for the OpenTelemetry layer alike. The spans of a request are `INFO`, so a level above `INFO` disabled them before either layer saw them.

## Fix

Each layer has its own filter. The level decides which lines are written. A span at `INFO` or above is always enabled for both layers, so the trace is sent and a line written inside it finds its trace id. A span below `INFO` follows the level, as a line does.

## Why the checks missed it

The one test of the layer built a subscriber without a filter. The smoke test checks traces and log lines only at the default level.

## What changed so it is caught next time

- `init` and the tests build the subscriber through the same function, filter included.
- A test runs a request at `WARN` and expects the `WARN` line with a trace id and no `INFO` line.
- A test sets `DEBUG` for one target and expects its `DEBUG` lines and none of another target.
