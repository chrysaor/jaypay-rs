# 0154. Kyverno checks the provenance of the images of this repository at admission

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

Decision [0133](0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md) gave every image of a candidate an attestation of its provenance, signed by `release.yml`, and made the tag, `make deploy-dev` and `make promote-prod` check it. A pod that a person or another tool creates in a cluster reaches the API server without that check. [#588](https://github.com/chrysaor/jaypay-rs/issues/588) asks the cluster itself to refuse an image of this repository without the attestation.

The owner first took the Sigstore policy-controller, with a warning on the local cluster and a refusal on AWS. The newest release of its image, v0.15.1 of 2026-03, had 56 findings that the scan of the third-party images blocks, and no release came after it. The owner then asked for a comparison of building it from source and of Gatekeeper, then of Kyverno, each installed on the local cluster:

| | Findings that block | Memory | Mode by |
| --- | --- | --- | --- |
| policy-controller v0.15.1 | 56 | about 58 MB | cluster |
| policy-controller built from its main branch | 1 | not measured | cluster |
| Gatekeeper v3.24.0 with the GitHub provider v0.7.0 | 0 and 9 | not measured | namespace |
| Kyverno v1.20.0, admission controller only | 2 in each of its two images | about 63 MB | namespace |

## Options

1. The policy-controller as released, with the 56 findings accepted.
2. The policy-controller built by this repository from a commit of its main branch.
3. Gatekeeper with the GitHub provider, which calls itself an early preview that is not for production.
4. Kyverno with only its admission controller.

The owner chose 4. It runs released images that Dependabot and the scans follow, its two findings are fixed upstream and wait for the next patch release, and it sets the mode by namespace, so an image that `make k8s-up` builds without a digest does not stop the local namespaces from being checked.

## Decision

- `deploy/kyverno` installs chart 3.10.0 of Kyverno, pinned by its SHA-256, with the images pinned by digest. The background, cleanup and reports controllers are off, and so are the admission reports that only the reports controller removes.
- Two `ImageValidatingPolicy` check every container, init container and ephemeral container of a pod in a namespace by its label `jaypay/image-provenance`: `jaypay-provenance-deny` refuses and `jaypay-provenance-warn` warns. Both check only the images `ghcr.io/chrysaor/jaypay-rs-*`, and both require an attestation of the predicate type `https://slsa.dev/provenance/v1` signed by `release.yml` of `chrysaor/jaypay-rs` through GitHub Actions at a branch `release/X.Y.Z`, the only ref at which `release.yml` attests. A run of `release.yml` from any other ref does not pass. An update of a pod that changes no image is not checked, so that a pod can lose a finalizer while the registry or the log cannot be reached.
- `make k8s-up` labels every namespace `warn`. `make cluster-up` labels `platform` `warn` and every other environment `deny`, runs two replicas of the controller spread over nodes with a PodDisruptionBudget that keeps one, labels the namespaces once the policies have their webhooks, and refuses a pod when the controller does not answer.
- The `charts` step checks the policies, the controllers and the overlays, and `make k8s-admission-check` sends a pod with and without provenance to the API server of each namespace.
- The two findings of the Kyverno images are accepted in `image-exceptions.json` until 2027-01-31.

## What we gave up

- Kyverno installs 22 CRDs, and the controller writes eight webhook configurations of its own, which `make cluster-down` removes by their label.
- An image of another registry is not checked.
- The local cluster only warns, so an image without provenance runs there.
- On AWS a pod waits for the controller. When both replicas are down, no pod of `dev`, `staging` or `prod` starts.
- The policy trusts any run of `release.yml` at a branch `release/X.Y.Z`. No ruleset protects those branches, and today only the owner can push to the repository. Whoever can push a release branch can change `release.yml` on it and sign an image that passes.

## When to decide again

- When someone other than the owner gets write access to the repository: a ruleset then limits who creates and pushes `release/**`, or the policy asks for more of the certificate.
- When Kyverno has no release that clears the findings before the exceptions end.
- When an image of another registry needs a signature of its own.

## Links

- [#588](https://github.com/chrysaor/jaypay-rs/issues/588)
- [0133](0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md)
- [0097](archive/0051-0100/0097-the-api-server-checks-every-pod-of-an-environment-against-three-rules.md)
