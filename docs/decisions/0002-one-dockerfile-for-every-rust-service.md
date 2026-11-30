# 0002. One Dockerfile builds every Rust service as a static binary on distroless, without BuildKit

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

[#1](https://github.com/chrysaor/jaypay-rs/issues/1) asks for a Dockerfile and the `make images` rule for a Rust service. The owner's brief for the work set the requirements: the rule takes only the name of the service, the image is small, a static binary or distroless, runs as a user other than root and builds for amd64 and arm64, the workspace is not compiled again for each service, the base images are pinned by digest, and the rule runs without buildx, because the local Docker has none and no new tool is installed. `release.yml` already runs `make images` natively on an amd64 and an arm64 runner and joins the two with `make push-manifest`.

## Options

The brief named a static binary or a distroless image. The PR weighed how to keep the dependencies from compiling again:

- Cache mounts of BuildKit, `RUN --mount=type=cache`. The legacy builder of the local Docker does not have them.
- `cargo-chef`. It is a new tool.
- A stage that copies only the manifests of the workspace with an empty source for every crate and builds the dependencies, written in the Dockerfile.

## Decision

`backend/Dockerfile` serves every service, and `make images` builds `jaypay/<service>` with `--build-arg SERVICE=<service>` for every service that `infra/docker/service-images.yaml` gives `pull_policy: never`.

- The builder is `rust:1.100.0-alpine` by digest, so the binary links musl statically. `rust-toolchain.toml` is copied first, and rustup installs its toolchain if the image ships another.
- The stage `skeleton` copies `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml` and the manifest of every crate, with an empty `lib.rs` or `fn main() {}` where the crate has one. The stage `build` compiles that skeleton with `cargo build --release --locked --workspace`, which compiles every dependency, then copies the source and builds the whole workspace once. Docker keeps the dependency layer while no manifest changes, and the build of the second service reuses every layer, because `SERVICE` is first read in the stage `binary`, which only copies its binary.
- The runtime is `gcr.io/distroless/static-debian13` by digest, with the binary as `/service`, `USER 10001:10001`, `EXPOSE 8080` and a health check that runs `/busybox wget` against `http://127.0.0.1:9080/actuator/health`, with the busybox of the Java images. The image of money-aggregation-service is about 3.3 MB.
- Dependabot watches the base images of `backend/`.

## What we gave up

- A change in any manifest compiles every dependency again, and a change in the source of one crate builds the whole workspace once, for every service.
- An image holds one service, so `make images` writes the shared build into the local layer cache once and copies a binary out of it per service.
- The health check needs busybox in the image, as the Java images do.

## When to decide again

When the local Docker or CI builds with BuildKit and cache mounts are allowed, or when the build of the workspace takes long enough to split.

## Links

- Issue [#1](https://github.com/chrysaor/jaypay-rs/issues/1)
