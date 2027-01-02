# The read-only agent runtime

English · [Japanese](runtime.ja.md) · [Korean](runtime.ko.md)

## Current behavior

`make knowledge` tests the offline knowledge agent. `make knowledge-review` rehearses registration and withdrawal in one CLI session. The rehearsal keeps authority in that process. Shared publication, withdrawal across sessions and durable runs are planned work. See [#953](https://github.com/chrysaor/jaypay-rs/issues/953).

## Offline comparison

Keep the independent Rust workspace and start with a fake engine and synthetic inputs. Exercise the same contract for ownership, cancellation, tool decisions, errors and limits before comparing an AWS SDK adapter with Rig. Engine selection follows the comparison. Evaluate retrieval separately using the same approved corpus and held-out questions for each search backend. The platform design is in [#514](https://github.com/chrysaor/jaypay-rs/issues/514). The evaluation criteria are in [#1020](https://github.com/chrysaor/jaypay-rs/issues/1020).

## Runtime authority

Bind each run to the authenticated operator, session and request. An engine may propose a tool call. The runtime checks the current role, allowed read-only operation and typed arguments before dispatch. Filter the audience before retrieval. Check each source revision and permission before model input, answer delivery, replay and citation access. If evidence is missing, withdrawn or inaccessible, withhold the answer and offer manual lookup.

Reserve each attempt and its maximum cost in durable state together with the shared budget before dispatch. Concurrent runs draw from the same budget. If the runtime loses its lease or cannot read the budget, stop. If a crash or timeout leaves dispatch uncertain, keep the reservation and stop automatic retries. On cancellation, stop starting work and discard late results. Stream progress and hold the answer until access, evidence and policy checks pass.

## Later trials

Cloud trials require separate approval for data, processing locations, spending and infrastructure. Keep live inference disabled during the offline comparison. Console integration follows [#211](https://github.com/chrysaor/jaypay-rs/issues/211). Keep manual lookup and existing operator controls available.
