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

## What the industry does

- Trivy documents `--ignore-unfixed` as the way to show only findings with a fixed version, and a `.trivyignore.yaml` entry per finding with `expired_at`, after which the finding shows again ([filtering](https://trivy.dev/latest/docs/configuration/filtering/), [VEX](https://trivy.dev/latest/docs/supply-chain/vex/)).
- The default vulnerability policy of Docker Scout, "No fixable critical or high vulnerabilities", counts CRITICAL and HIGH findings with `fixable_only: true` and a grace period of 0 days ([policies](https://docs.docker.com/scout/policy/), [configuration](https://docs.docker.com/scout/policy/configure/)).
- NIST SP 800-190, section 4.1.1, asks for quality gates that stop images with findings above a chosen threshold, and for findings visible in central reports ([SP 800-190](https://nvlpubs.nist.gov/nistpubs/SpecialPublications/NIST.SP.800-190.pdf)). It does not separate findings with and without a fix.
- Amazon Inspector, the scanner of ECR, marks each finding with "Fix available" YES, NO or PARTIAL, and shows "None available" as the fixed version ([finding details](https://docs.aws.amazon.com/inspector/latest/user/findings-understanding-details.html)).
- Harbor accepts findings through a CVE allowlist per system or project with an expiry date ([allowlist](https://goharbor.io/docs/main/working-with-projects/project-configuration/configure-project-allowlist/)).
- FedRAMP sets timeframes to mitigate or remediate by impact, and asks for partial mitigation, prompt and persistent, where full remediation is not possible ([Rev5 vulnerability detection and response](https://www.fedramp.gov/2026/providers/rev5/c/vulnerability-detection-and-response/)). CISA BOD 19-02 gave 15 days for critical and 30 days for high findings, and was replaced by the risk-based BOD 26-04 ([BOD 19-02](https://www.cisa.gov/news-events/directives/bod-19-02-vulnerability-remediation-requirements-internet-accessible-systems)).
- SLSA covers the build and its provenance, and names vulnerabilities only as a possible future track ([SLSA FAQ](https://slsa.dev/spec/v1.0/faq)).
- No page of GitHub that we read gives GHCR a scan or a policy of its own.

## Decision

On 2026-12-07 the owner decided that the scan fails the way the industry recommends. The first version of this record failed on every HIGH or CRITICAL finding, with or without a fix. That version and the list from what the stacks run were chosen in the pull request of #21.

- `scripts/image_scan.py` lists the images from what the stacks run: every image of `infra/docker/compose.yaml` that is not built as `jaypay/<name>`, the image of the last `FROM` of any other Compose build, and every image in the rendered charts and pinned installs of `build/charts` that is not published by this repository. `make third-party-images` prints the list, 15 images on 2026-12-07.
- `make scan-third-party-images` scans each image from its registry as `linux/amd64`, and `make scan-images` the images of `make images` from Docker, with the pinned Trivy image and the same rules.
- A CRITICAL or HIGH finding with a fixed version fails, unless `image-exceptions.json` accepts it, as Docker Scout does by default and as `--ignore-unfixed` filters. It means a newer package exists that the image does not ship.
- A CRITICAL or HIGH finding without a fixed version does not fail. The output and the summary of the workflow run list each one with the day it was published. Once a fix is published, the finding fails like any other, as a Trivy filter on fixed findings does.
- A finding without a fix that waits more than 30 days if CRITICAL or 90 days if HIGH is marked as past its limit and shown as a warning in the workflow. The limits are ours, the same as the longest exceptions below. They follow the order of the old BOD 19-02 deadlines, not their days, because FedRAMP and BOD 26-04 now set deadlines by risk rather than by severity.
- MEDIUM, LOW and UNKNOWN findings are counted and do not fail.
- An exception groups the findings of one image and one severity: the image repository, the severity, the reason, the issue, the expiry, and the findings, each an id and a package. One reason then stands for one upstream image instead of being copied to each finding, as a Harbor allowlist holds many findings under one expiry.
- An exception for CRITICAL findings lasts at most 30 days, for HIGH findings 90 days. The CRITICAL ones come back first, so the exceptions no longer expire on one day, and a finding rescored from HIGH to CRITICAL fails again.
- An expired exception accepts nothing, as an expired `.trivyignore.yaml` entry. An exception that lists a finding the scan no longer reports with a fixed version fails the scan, so the file holds only what is still true. The `scripts` step of `make verify` checks the file.
- `.github/workflows/images.yml` scans every third-party image daily and by hand, and on a pull request that changes the images, the charts, the exceptions or the scan, it scans only the images that the pull request adds or changes, compared with the list of its base.

## What we gave up

- The first scan of all 15 images on 2026-12-07 found 8 CRITICAL and 253 HIGH findings, 259 of them with a fixed version, mostly in Alpine packages, Go modules and Java libraries that the upstream images ship. Moving the pins within their major version, PostgreSQL 18.4 to 18.7, ClickHouse 26.11.5.8 to 26.11.12.3, Argo CD v3.5.9 to v3.6.4 with its Redis, and Valkey 8.1.12 to its latest rebuild, left 4 CRITICAL and 111 HIGH findings. Every image that still has one runs the newest release of its major version, or, for the rate limit of Envoy Gateway and the Redis of Argo CD, the image their newest install names.
- Of these 115 findings, 2 have no fix, one in Vault and one in the JDK of Keycloak, and are listed only. The other 113 need exceptions: 112 findings of the third-party images in 13 exceptions, 3 for CRITICAL findings until 2027-01-06 and 10 for HIGH findings until 2027-03-01, and 1 of the Grafana image. The industry rule spares only 2 of them, because nearly every finding has a fix that the upstream image has not taken yet.
- A finding without a fix can stay in a running image for as long as upstream ships none. The scan shows it and marks it once it is past its limit, but replacing the image is a decision of a person.
- The scan of a third-party image reads its `linux/amd64` image, in CI and by default on a laptop, so the result does not depend on the machine. A finding only in `linux/arm64` is not seen.
- The image of the Envoy proxies that Envoy Gateway starts in the cluster is chosen by the controller and is in no rendered manifest, and `kindest/node` and the tool images of `make verify` do not run in a stack, so none of them is scanned.
- A finding that appears in a third-party image after the last daily run is seen at the next one.

## When to decide again

- When the exceptions grow faster than the pins move, for example when a base image is not rebuilt for months. Then the image may be replaced or built here, as decision 0083 does for Grafana.
- When an environment that is kept runs, and its images need a scan of what the cluster runs rather than of the repository, or a deadline by risk as BOD 26-04 sets.

## Links

- Issue [#21](https://github.com/chrysaor/jaypay-rs/issues/21)
- Decision [0083](0083-grafana-runs-an-image-that-holds-its-plugin.md)
