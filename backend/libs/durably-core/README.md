# durably-core

The pieces that `durably-outbox` and `durably-deadline` share. Most applications do not depend on it directly.

- `BoxError`: the error a handler or a transport returns.
- `Backoff`: a delay that starts at `first` and doubles after each failed attempt, up to `max`.
- `run_until`: the loop behind `DeadlineWorker::run` and `Dispatcher::run`. It calls a step until a shutdown future completes, waits a poll interval when the step found no work or failed, and logs a failed step through `tracing`. A step that has started always finishes.

## What it does not guarantee

`run_until` does not stop a step in the middle. A step that hangs keeps the loop from seeing the shutdown.

## License

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at your option. A contribution you submit for inclusion in this crate is licensed under both, without additional terms.
