# 0033. Every environment logs at INFO, and one service is lowered through its values

## Release

0.12.0 (unreleased)

## Status

accepted

## Context

A service reads its log levels from `RUST_LOG` at the start and runs at `INFO` without it. No environment sets it. Nothing recorded which level development, staging and production run at, or how the level of one service is changed while a problem is traced. [#143](https://github.com/chrysaor/jaypay-rs/issues/143) asked for both.

The level is a threshold: at `INFO` a service writes its `ERROR`, `WARN` and `INFO` lines and no `DEBUG` line.

## Options

The levels of the environments:

- `INFO` in all three.
- `DEBUG` in development, `INFO` in staging and production.
- `INFO` in development and staging, `WARN` in production.
- `DEBUG` in development, `INFO` in staging, `WARN` in production.

How the level of one service changes:

- The values of the environment, which restart the pod.
- An endpoint that changes the level of a running service.
- Nothing new: an operator edits the Deployment by hand.

## Decision

The owner decided on 2026-12-03.

- Development, staging and production all run at `INFO`, so staging shows what production will show.
- The level of one service is changed in the values of its environment, `RUST_LOG` under `env` in `deploy/envs/<env>/service/<service>.yaml`, and with a second Compose file on Compose. [docs/services.md](../services.md#log-levels) has the steps. No new image is needed.
- The dependency components keep their own defaults.
- The level decides which lines are written and nothing else. A service above `INFO` still sends its spans, [#142](https://github.com/chrysaor/jaypay-rs/issues/142).

## What we gave up

- No `DEBUG` line exists until somebody lowers a service, and lowering it replaces the pod, so the state of the process that had the problem is gone.
- Production stores the `INFO` lines too, which is most of the volume.

## When to decide again

- When a problem has to be traced in a process that must not restart.
- When the retention of [#145](https://github.com/chrysaor/jaypay-rs/issues/145) shows that the `INFO` lines of production cost too much.

## Links

- [#143](https://github.com/chrysaor/jaypay-rs/issues/143), [#142](https://github.com/chrysaor/jaypay-rs/issues/142), [#144](https://github.com/chrysaor/jaypay-rs/issues/144)
