# 0083. Grafana runs an image that holds its plugin

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

Grafana ran the upstream image and installed `grafana-clickhouse-datasource` from grafana.com each time it started with an empty `/var/lib/grafana`, through `GF_PLUGINS_PREINSTALL_SYNC`. When the download timed out, Grafana exited and was started again. On 2026-12-05 `make k8s-up` reported two restarts of `grafana-0` with `failed to install plugin grafana-clickhouse-datasource@4.23.5: ... context deadline exceeded`, see [#185](https://github.com/chrysaor/jaypay-rs/issues/185).

The start of a workload depended on a site outside the cluster, the node needed Internet access for it, and the plugin that ran was not fixed by the digest of an image. An environment on AWS that is destroyed after use downloaded the plugin on every start.

## Options

- Leave it.
- An image of our own: the upstream image with the plugin installed at build time.
- An init container that downloads the plugin before Grafana starts.
- A persistent volume that keeps the plugin after the first download.

## Decision

The owner picked the image of our own on 2026-12-05.

- `infra/docker/grafana/Dockerfile` downloads version 4.23.5 of the plugin for the architecture it builds on, checks the file against the SHA-256 it pins for `linux/amd64` and `linux/arm64`, the values grafana.com publishes for that version, and installs it in `/usr/share/grafana/plugins`, outside the data volume. Grafana checks the signature of the plugin when it loads it.
- The image turns off what would call grafana.com: the plugin installs at the start, the plugin catalog, the retrieval of the signing key, which then comes from the Grafana binary, and the checks for updates. Started with `--network none`, it loads the plugin and logs no attempt to reach grafana.com.
- `make images` builds `jaypay/grafana` and `make scan-images` scans it. The release workflow builds, scans and publishes it as `ghcr.io/chrysaor/jaypay-rs-grafana` with the images of the services, because `make push`, `make push-manifest` and `make promote` take every name of `IMAGES` but `gateway`.
- The scan of the first build found 18 HIGH findings, all from the upstream image: OpenSSL and busybox in Alpine, and Go modules in the plugins that Grafana bundles. The image updates the Alpine packages and keeps only the bundled plugins it uses, `prometheus`, and `canvas`, which Grafana expects. One finding stays, in the `grafana` binary, accepted in `image-exceptions.json` until 2027-01-31, see decision [0084](0084-the-stacks-scan-the-third-party-images-they-run.md).
- Compose builds and runs `jaypay/grafana` with `pull_policy: never`. The dependency chart takes `pullPolicy: Never` with `localhost/jaypay-rs-<name>:working-tree`, and `deploy/envs/platform` runs Grafana that way. `make k8s-up` loads the image into the node, as it loads the images of the services, and restarts the StatefulSet when the image changed. `make verify STEPS=charts` expects that image for every service that Compose builds as `jaypay/<name>`.

## What we gave up

- The build needs grafana.com and the Alpine mirrors. A build on another day can take other Alpine packages, so two builds of one commit can differ. The image that a release publishes is fixed by its digest.
- A new plugin version is three values in the Dockerfile, set by hand. Dependabot moves the Grafana image, not the plugin.
- Grafana no longer offers the bundled data sources that JayPay does not provision, such as Loki, Tempo or MySQL, and nobody installs a plugin from the catalog.
- The environment repository has to name the release candidate of `jaypay-rs-grafana` by its digest in `platform/dependency/grafana.yaml`. `make deploy-dev` writes only `dev/service.yaml` and `dev/frontend.yaml`, so that line is changed by hand for now.

## When to decide again

- When Grafana needs a second plugin, or the plugin publishes no checksum for an architecture we build.
- When `make deploy-dev` learns to pin the digests of the platform images.

## Links

- Issue [#185](https://github.com/chrysaor/jaypay-rs/issues/185)
- Decision [0084](0084-the-stacks-scan-the-third-party-images-they-run.md)
