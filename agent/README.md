# JayPay agent

Choose a document by the task at hand. The English version is the original.

| Task | English | Japanese | Korean |
| --- | --- | --- | --- |
| Understand the retrieval design and its limits | [Design](docs/design/retrieval.en.md) | [Design](docs/design/retrieval.ja.md) | [Design](docs/design/retrieval.ko.md) |
| Run the wallet review exercise and prepare a FAQ | [Guide](docs/guides/wallet-review.en.md) | [Guide](docs/guides/wallet-review.ja.md) | [Guide](docs/guides/wallet-review.ko.md) |
| Choose boundaries for a wallet procedure | [English](docs/design/chunking.en.md) | [Japanese](docs/design/chunking.ja.md) | [Korean](docs/design/chunking.ko.md) |
| Compare embeddings, retrieval and generation | [English](docs/evaluation/experiments.en.md) | [Japanese](docs/evaluation/experiments.ja.md) | [Korean](docs/evaluation/experiments.ko.md) |
| Plan a staff pilot and rollback | [English](docs/operations/pilot.en.md) | [Japanese](docs/operations/pilot.ja.md) | [Korean](docs/operations/pilot.ko.md) |

The executable is an offline experiment. It reads the [wallet runbook](../docs/runbooks/wallet-top-ups.md) and [flow states](../docs/flow-states.md) from the checkout. The publishing workflow is tracked in [#953](https://github.com/chrysaor/jaypay-rs/issues/953).
