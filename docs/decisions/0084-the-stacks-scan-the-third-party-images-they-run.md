# 0084. The stacks scan the third-party images they run

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

`make scan-images` and `release.yml` scanned the images this repository builds. The images the stacks only run, such as Keycloak, PostgreSQL and Kafka, were pinned by digest but never scanned, see [#21](https://github.com/chrysaor/jaypay-rs/issues/21). Trivy 0.76.2 on `quay.io/keycloak/keycloak:26.8.2` reported 6 HIGH and 0 CRITICAL findings: four in sqlite-libs and one in the JDK with no fixed version, and one in guava that a later guava fixes. The issue left two questions: whether the third-party images join the scan, and whether a HIGH finding with no fixed version fails it.

## Options

- Scan the third-party images and fail on every HIGH or CRITICAL finding that no exception accepts.
- Fail only on a finding with a fixed version, and list the others.
- Report the findings and fail on none.
- For the list: write the images into a file, or take them from what the stacks run.

## Decision

The first and the second option for the list were chosen in the pull request of #21, and the owner may overrule each.

- `scripts/image_scan.py` lists the images from what the stacks run: every image of `infra/docker/compose.yaml` that is not built as `jaypay/<name>`, the image of the last `FROM` of any other Compose build, and every image in the rendered charts and pinned installs of `build/charts` that is not published by this repository. `make third-party-images` prints the list, 15 images on 2026-12-07.
- `make scan-third-party-images` scans each image from its registry, and `make scan-images` the images of `make images` from Docker, with the pinned Trivy image and the same rules. A CRITICAL or HIGH finding fails, with or without a fixed version, unless `image-exceptions.json` accepts it. MEDIUM, LOW and UNKNOWN findings are counted and do not fail.
- An exception names the image repository, the finding, the package, the reason, the issue and the day it expires, at most 90 days ahead. An expired exception accepts nothing, and an exception of a scanned image that matches no finding fails the scan, so the file holds only what is still true. The `scripts` step of `make verify` checks the file.
- `.github/workflows/images.yml` scans every third-party image daily and by hand, and on a pull request that changes the images, the charts, the exceptions or the scan, it scans only the images that the pull request adds or changes, compared with the list of its base.

## What we gave up

- The first scan of all 15 images on 2026-12-07 found 8 CRITICAL and 253 HIGH findings, 259 of them with a fixed version, mostly in Alpine packages, Go modules and Java libraries that the upstream images ship. Moving the pins within their major version, PostgreSQL 18.4 to 18.7, ClickHouse 26.11.5.8 to 26.11.12.3, Argo CD v3.5.9 to v3.6.4 with its Redis, and Valkey 8.1.12 to its latest rebuild, left 4 CRITICAL and 111 HIGH findings. Every image that still has one runs the newest release of its major version, or, for the rate limit of Envoy Gateway and the Redis of Argo CD, the image their newest install names. `image-exceptions.json` accepts these 115 findings with 114 exceptions until 2027-03-01 under #21, 40 of them for PostgreSQL. Only 2 of the findings have no fixed version, so failing only on a finding with a fixed version would have spared 2 exceptions of 114.
- A HIGH finding without a fixed version fails too, so it needs an exception every 90 days at most, which costs a person the review.
- The scan of a third-party image reads its `linux/amd64` image, in CI and by default on a laptop, so the result does not depend on the machine. A finding only in `linux/arm64` is not seen.
- The image of the Envoy proxies that Envoy Gateway starts in the cluster is chosen by the controller and is in no rendered manifest, and `kindest/node` and the tool images of `make verify` do not run in a stack, so none of them is scanned.
- A finding that appears in a third-party image after the last daily run is seen at the next one.

## When to decide again

- When the exceptions grow faster than the pins move, or the owner wants the HIGH findings without a fixed version listed instead of failing.
- When an environment that is kept runs, and its images need a scan of what the cluster runs rather than of the repository.

## Links

- Issue [#21](https://github.com/chrysaor/jaypay-rs/issues/21)
- Decision [0083](0083-grafana-runs-an-image-that-holds-its-plugin.md)
