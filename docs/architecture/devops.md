# DevOps

How a change is checked, built, released, deployed and taken back. The detail is in [CONTRIBUTING](../../CONTRIBUTING.md), the [deployment guide](../../deploy/README.md) and the Automated checks of [SECURITY](../../SECURITY.md#automated-checks). What an environment runs today and the history of its deployments are in the private environment repository, not here.

## Current Architecture

```mermaid
flowchart LR
  pr[Pull request] -->|gate and security checks| main
  main -->|whole stack smoke test| release[release/X.Y.Z]
  release -->|build once, scan, publish| candidate[Candidate images and charts]
  candidate -->|tag: same digests, new name| version[vX.Y.Z]
  version -->|pull request in the environment repository| argo[Argo CD]
  argo --> cluster[Cluster]
```

Current.

| Stage | What runs | What it stops |
| --- | --- | --- |
| A machine | `make verify`, one command for every check | A difference between what a developer and CI check |
| Pull request | `ci.yml` runs every step of the gate, the backend tests for the crates the change affects, `security.yml` the security jobs behind one check, and `pull-request-labels.yml` labels it `schema`, `contract`, `workload` or `gate` by the files it changes. | Broken code, a vulnerable dependency, a committed secret |
| Push to `main` | `smoke.yml` builds every image, starts the stack on Compose and runs the scenarios | Parts that pass alone and fail together |
| Push to `release/**` | `release.yml` builds and scans both platforms in parallel, runs smoke on the amd64 images and verifies image archives in separate publishing jobs. The candidate checks CI and Security for the same push | An image that was not checked |
| Tag `vX.Y.Z` | The tag gives the version to the digests of the candidate and builds nothing. It fails when it is not on the tip of its release branch, or when its message does not name the list of digests of that candidate | A release that differs from what was checked |
| Every day | `images.yml` scans the images of others that `main` or the newest release runs, and those of the newest release, and a digest of the open alerts goes to a channel | A vulnerability published after a release |

- **Branches**: `main` is the one long-lived branch and takes every change through a pull request. A release branch is cut from it, takes only backports and is not merged back. A tag waits for the word of the owner. [Release Flow](../runbooks/release-flow.md) has the steps.
- **Deployment**: Argo CD syncs resources with the charts, prunes removed resources and repairs drift. If an input file disappears from the external environment repository, the ApplicationSet keeps existing Applications. A deployment is a pull request there that pins the chart version and the digest of every workload. `make deploy-dev` writes it from a candidate, and `make promote-prod` copies what `dev` runs once that version is released. The Dev command checks service identity compatibility against the rendered manifests before writing the change. See [Deploy, promote and roll back](../../deploy/README.md#deploy-promote-and-roll-back). On a new external cluster, both ApplicationSets sync only the native Pod policies at a fixed commit until admission checks pass. They expand at that commit before resuming branch tracking.
- **Taking a release back**: a revert of that pull request. The schema is never reverted, which is why the previous release must run on it. It never goes past [the oldest release to go back to](../runbooks/release-flow.md#the-oldest-release-to-go-back-to), which is 0.23.0.
- **Environments**: Each cluster runs `platform` and one workload environment. [Kind](../../deploy/README.md#local-cluster) selects working-tree `local` or repository-backed `dev`. An [external cluster](../../deploy/README.md#a-cluster-that-exists) requires `K8S_ENVIRONMENT=dev` or `prod`.

The local Dev compatibility check renders a proposed chart revision with an environment snapshot and checks service identity and platform alert routing. [Deployment guide](../../deploy/README.md#check-dev-compatibility-with-a-proposed-chart-revision).

The local OCI rehearsal compares packaged service charts with the working tree and exercises pinned sources in Argo CD manifest generation. [Deployment guide](../../deploy/README.md#local-oci-chart-rehearsal).

The [Dev inventory rehearsal](../runbooks/runtime-image-inventory.md) groups synthetic running containers by repository, platform and child digest. It also compares supplied Trivy reports with the snapshot and counts scan failures.

An opt-in experiment can reuse verified dependency layers for native amd64 Smoke on `main`. The switch defaults to off. See decision [0293](../decisions/0293-main-smoke-can-reuse-verified-build-dependencies.md).

## Assessment

| Capability | State | Evidence and scope |
| --- | --- | --- |
| CI and a machine run the same gate | Implemented | `ci.yml` calls `make verify` with every step. A pull request and a machine test the affected crates, `main` and a release branch test all, [0294](../decisions/archive/0.23.0/0294-a-pull-request-tests-the-services-it-affects-and-main-tests-all.md) |
| The gate catches what it claims to catch | Verified | `make verify-selftest` plants a fault for each check, and CI runs it when a check can change, [0105](../decisions/archive/0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) |
| A release is the candidate that was checked | Implemented | `scripts/release/release_publication.py` and its tests. The release holds the list of digests that the tag names, [0247](../decisions/archive/0.23.0/0247-a-release-is-the-list-of-digests-its-tag-names.md). The workflow itself runs only on a release branch, so a change of it first runs at the next release |
| An image names the workflow and the commit that built it | Implemented | An attestation for each image. The tag refuses a candidate without one, and `make deploy-dev` and `make promote-prod` a digest without one, [0133](../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md). Its first run is the candidate of 0.19.0 |
| An image carries the list of what is in it | Implemented | Two lists for each platform, CycloneDX and SPDX, attested to the digest. [0133](../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md). The first run is the candidate of 0.19.0 |
| The cluster refuses an image without a valid attestation | Implemented | Kyverno refuses it in the environments on AWS and warns on the local cluster, [0154](../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md). It has not run on AWS yet |
| The cluster refuses a pod that breaks a pod rule | Implemented | `make deploy-dev` and `make promote-prod` write the refusal next to the digests in the environment repository, and the local cluster warns, [0165](../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md). It has not run on AWS yet |
| A deployment is taken back | Implemented | The steps of the [deployment guide](../../deploy/README.md#gitops). No drill is recorded here |
| A schema change runs before the pods that need it | Partial | money-service only: two Jobs of the chart `service` in sync waves before its Deployment, and its pods refuse a schema they were not built for, [0196](../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md). No cluster has synced them yet |
| A candidate reaches `dev` without a person | Not Implemented | A person runs `make deploy-dev` and opens the pull request |
| A deployment is checked after the sync | Partial | `make k8s-smoke` exists and a person runs it |
| A rollout goes to a part of the traffic first and stops by itself | Planned | [#32](https://github.com/chrysaor/jaypay-rs/issues/32) |
| An environment like production is tried before production | Not Implemented | `staging` is empty, and `prod` has values and no cluster |
| How often and how fast changes go out is measured | Not Implemented | No issue yet |

## Target Architecture

- The environment repository holds the Argo CD configuration, and the charts go out by version, [#194](https://github.com/chrysaor/jaypay-rs/issues/194).
- A release candidate is published in half the time: one run of the gate and images built once, [#396](https://github.com/chrysaor/jaypay-rs/issues/396).
- Proposed, not decided: a candidate opens the deployment pull request for `dev` by itself, the smoke test runs after the sync, and a record in the environment repository names the commit of each repository and the digest of each workload of a deployment.

## Architecture Evolution

| Release | Change | Record |
| --- | --- | --- |
| 0.10.0 | One Dockerfile builds every service as a static binary on distroless | [0002](../decisions/archive/0.10.0/0002-one-dockerfile-for-every-rust-service.md) |
| 0.10.0 | The local cluster runs on kind | [0016](../decisions/archive/0.10.0/0016-the-local-cluster-runs-on-kind.md) |
| 0.14.0 | The environments are local, dev, staging and prod, and a candidate publishes its charts by version | [0043](../decisions/archive/0.14.0/0043-the-environments-are-local-dev-staging-and-prod.md), [0045](../decisions/archive/0.14.0/0045-a-release-candidate-publishes-its-charts-by-version.md) |
| 0.15.0 | The stacks scan the images of others | [0084](../decisions/archive/0.15.0/0084-the-stacks-scan-the-third-party-images-they-run.md) |
| 0.16.0 | CI runs the self-test when the checks can change, and the backend tests in three jobs | [0105](../decisions/archive/0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) |
| 0.19.0 | The security jobs run by what changed behind one gate, and notices go to two channels | [0130](../decisions/archive/0.19.0/0130-the-security-jobs-run-by-what-changed-behind-one-gate.md), [0132](../decisions/archive/0.19.0/0132-security-notices-go-to-two-channels-and-hold-counts-and-links.md) |
| 0.19.0 | An image of a candidate carries its provenance, and a tag checks it | [0133](../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md) |
| 0.19.0 | The self-test of the gate runs in four jobs at once, and not for a line of the changelog alone | [0135](../decisions/archive/0.19.0/0135-the-self-test-runs-in-four-jobs-and-not-for-a-line-of-the-changelog-alone.md) |
| 0.20.0 | Kyverno checks the provenance of an image when a pod is created, and the environment repository refuses a pod that breaks a pod rule | [0154](../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md), [0165](../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md) |
| 0.24.0 (unreleased) | The candidate reuses the gate of its push and the scanned amd64 images for smoke | [0188](../decisions/0188-release-candidates-use-the-gate-of-the-same-push.md) |
| 0.21.0 | The migrations of money-service run in Jobs before its Deployment | [0196](../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md) |
| 0.23.0 | One long-lived branch, `main`, and a release is tagged on the tip of its own branch | [0246](../decisions/archive/0.23.0/0246-release-flow-with-one-main-branch.md) |
| 0.23.0 | A release holds the list of its digests, and `prod` takes only a locked release | [0247](../decisions/archive/0.23.0/0247-a-release-is-the-list-of-digests-its-tag-names.md) |
| 0.23.0 | A pull request tests the crates it affects, and `main` tests all | [0294](../decisions/archive/0.23.0/0294-a-pull-request-tests-the-services-it-affects-and-main-tests-all.md) |

## Next Steps

- [#493](https://github.com/chrysaor/jaypay-rs/issues/493): a scan of the gateway of a running stack for each candidate.
- [#396](https://github.com/chrysaor/jaypay-rs/issues/396): a faster candidate.
- [#194](https://github.com/chrysaor/jaypay-rs/issues/194) and [#129](https://github.com/chrysaor/jaypay-rs/issues/129): the environment repository.
- [#32](https://github.com/chrysaor/jaypay-rs/issues/32): a rollout that is judged.
