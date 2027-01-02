# JayPay agent

## Agents

The [Cargo workspace](Cargo.toml) discovers one package per directory under `agents/`. Each agent owns its source and tests. Keep the workspace lockfile here. The [knowledge agent](agents/knowledge/) is the default offline package for `make knowledge` and `make knowledge-search`. Use `make knowledge-review` to rehearse registration and withdrawal with one committed FAQ. Give the next agent its own directory and command so adding it cannot change which program handles a knowledge query. Keep its approval and withdrawal fixture in the same package so a move cannot leave those checks behind.

## Documents

Choose a document by the task at hand. The English version is the original.

| Task | English | Japanese | Korean |
| --- | --- | --- | --- |
| Search the service manual by audience and screen message | [English](docs/manual/index.en.md) | [日本語](docs/manual/index.ja.md) | [Korean](docs/manual/index.ko.md) |
| Understand the retrieval design and its limits | [Design](docs/design/retrieval.en.md) | [Design](docs/design/retrieval.ja.md) | [Design](docs/design/retrieval.ko.md) |
| Plan the read-only runtime and offline engine comparison | [English](docs/design/runtime.en.md) | [日本語](docs/design/runtime.ja.md) | [Korean](docs/design/runtime.ko.md) |
| Run the wallet review exercise and prepare a FAQ | [Guide](docs/guides/wallet-review.en.md) | [Guide](docs/guides/wallet-review.ja.md) | [Guide](docs/guides/wallet-review.ko.md) |
| Choose boundaries for a wallet procedure | [English](docs/design/chunking.en.md) | [Japanese](docs/design/chunking.ja.md) | [Korean](docs/design/chunking.ko.md) |
| Measure retrieval on the service manual | [English](docs/evaluation/local.en.md) | [Japanese](docs/evaluation/local.ja.md) | [Korean](docs/evaluation/local.ko.md) |
| Compare embeddings, retrieval and generation | [English](docs/evaluation/experiments.en.md) | [Japanese](docs/evaluation/experiments.ja.md) | [Korean](docs/evaluation/experiments.ko.md) |
| Plan a staff pilot and rollback | [English](docs/operations/pilot.en.md) | [Japanese](docs/operations/pilot.ja.md) | [Korean](docs/operations/pilot.ko.md) |

The executable is an offline experiment. It reads the [wallet runbook](../docs/runbooks/wallet-top-ups.md) and [flow states](../docs/flow-states.md) from the checkout. The publishing workflow is tracked in [#953](https://github.com/chrysaor/jaypay-rs/issues/953).
