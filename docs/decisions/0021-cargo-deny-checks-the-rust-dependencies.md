# 0021. cargo-deny checks the Rust dependencies in make verify

## Release

0.11.0 (unreleased)

## Status

accepted

## Context

Trivy reads `backend/Cargo.lock` for known vulnerabilities. Nothing checked for unmaintained or yanked crates, for licences, or for where a crate comes from, see [#98](https://github.com/chrysaor/jaypay-rs/issues/98). The owner approved cargo-deny on 2026-12-03.

The issue asks for an image pinned by digest, as the other tools of `make verify` run. cargo-deny publishes no image, only release archives for each platform.

## Options

For how it runs:

- Build an image of cargo-deny in this repository.
- Run the release archive, pinned by SHA-256, in a Rust image pinned by digest.
- Install it on the host with `cargo install`.

For the licences:

- Allow what the lock file needs today and nothing more.
- Allow a wider list of permissive licences ahead of need.

## Decision

- The step `dependencies` of `make verify` runs cargo-deny 0.22.2 from its release archive for Linux, which `scripts/verify.sh` pins by SHA-256 for `aarch64` and `x86_64`, in `rust:1.100.0-bookworm` pinned by digest. That image has cargo, which cargo-deny calls, and git, with which it fetches the RustSec database. Nothing is installed on the host, and no image is built for it.
- CI runs the step on every PR and push, not only when `backend/` changes, because an advisory appears without a change in the repository.
- `backend/deny.toml` allows `Apache-2.0`, `BSD-3-Clause`, `ISC`, `MIT`, `Unicode-3.0` and `Zlib`. Each of the 368 packages of the lock file of 2026-12-03 is covered by these six, and none of them asks that the source of the services is published. A crate under another licence fails the step and is decided then.
- An advisory, an unmaintained crate and a yanked version fail the step. So do a registry other than crates.io, a git source, and a dependency without a version requirement, other than a path inside the workspace.
- Several versions of one crate are allowed. The lock file holds them through its dependencies, and the step would fail on what the project cannot change.
- Two advisories are ignored, each with its reason in `backend/deny.toml`: `RUSTSEC-2026-0543`, chrono is unmaintained, until [#101](https://github.com/chrysaor/jaypay-rs/issues/101) replaces it, and `RUSTSEC-2026-0440`, astral-tokio-tar is unmaintained, which comes with testcontainers 0.28.0, the newest release, and which only tests build.
- The path dependencies on the durably crates name version `0.1.0`, because a crate that can be published may not depend on a path alone. `pin-project-lite` moves from the yanked 0.2.18 to 0.2.19.

## What we gave up

- The step needs the network: it downloads the crates of the lock file once into `build/install/cargo-deny-home` and fetches the RustSec database in every run.
- A new advisory fails the gate of a PR that did not cause it.
- Dependabot does not update the version and the checksums of cargo-deny in `scripts/verify.sh`, nor the digest of the Rust image there.

## When to decide again

When cargo-deny publishes an image, when a dependency needs a licence outside the six, or when the ignored advisories are closed.

## Links

- Issue [#98](https://github.com/chrysaor/jaypay-rs/issues/98)
- Issue [#101](https://github.com/chrysaor/jaypay-rs/issues/101)
