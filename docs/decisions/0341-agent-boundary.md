# 0341. Compare read-only engines inside an independent Rust workspace

## Release

0.24.0 (unreleased)

## Status

accepted for offline comparison on 2027-01-02. Provider selection, live access and console delivery remain open.

## Context

The [local study](../../agent/docs/evaluation/local.en.md) measured retrieval on 378 related questions. It cannot establish answer safety or access after withdrawal. When one local session withdrew a revision, the other could still open its copy. Changes under the agent workspace alone could skip the knowledge tests when no backend crate needed a test.

## Options

A separate repository can isolate releases but splits reviews of approved sources and fixtures. An independent workspace in this repository keeps those changes together. A direct SDK adapter gives the runtime explicit control of dispatch. Rig can reduce adapter code if it passes the same tests. Defer the Strands preview until its added dependencies have a measurable benefit.

## Decision

Keep the workspace and lockfile independent of payment services. Run the existing locked offline knowledge tests in their own CI job. Require its success in the existing backend summary that release candidates depend on. Compare a fake engine first, then test the direct SDK and Rig against one contract. Only the runtime may dispatch a typed read. Bind the run to the verified operator and session. Reserve a unique attempt and its maximum cost against the shared budget atomically before dispatch. Stop on an unknown outcome. Check permission and approved revisions again before releasing an answer or citation.

Keep the pgvector and managed retrieval comparison separate from generation. Use the same reviewed multilingual evidence. Preserve manual lookup and block live calls until cost and data boundaries are approved.

## What we gave up

The independent job adds runner time. A process-local test cannot prove durable publication, cross-instance isolation, provider behavior or cost. Additional adapters need locked dependency, license and advisory checks before adoption.

## When to decide again

Choose an engine only after testing cancellation, two workers, loss of authority and lost replies. Keep console work behind [#211](https://github.com/chrysaor/jaypay-rs/issues/211). Disable assisted lookup if a withdrawn source or unsupported instruction reaches an answer.

## Links

- [Reviewed comparison and rollout](https://github.com/chrysaor/jaypay-rs/issues/514)
- [Read-only runtime](../../agent/docs/design/runtime.en.md)
- [Publication and withdrawal](https://github.com/chrysaor/jaypay-rs/issues/953)
