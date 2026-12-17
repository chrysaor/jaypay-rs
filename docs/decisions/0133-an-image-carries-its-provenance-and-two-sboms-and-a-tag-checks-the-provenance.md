# 0133. An image carries its provenance and two SBOMs, and a tag checks the provenance

## Release

0.19.0

## Status

accepted

## Context

A chart pins every image by digest, and a tag `vX.Y.Z` gives the name to the digests of a release candidate without building again. That says an image did not change. It does not say who built it or from which commit: whoever can write to the registry can push another image under the same name, and nothing tells the two apart. Nothing lists what an image holds either, so a vulnerability published after a release is found only by pulling and scanning the images again. [#492](https://github.com/chrysaor/jaypay-rs/issues/492) names the change. The owner read the options in a report on 2026-12-11, took what it recommended, and asked for SPDX next to CycloneDX.

The registry answers the referrers API of OCI with 404, read on 2026-12-11.

## Options

For the signature and the provenance:

1. Artifact attestations of GitHub, with the action `actions/attest`.
2. cosign with a short-lived certificate, and the provenance document put together in the workflow.
3. A key pair kept as a secret.

For the SBOM:

1. CycloneDX, written by Trivy.
2. SPDX, written by Trivy.
3. Both.

For where the provenance is checked:

1. Where a tag promotes a candidate and where a digest is written to the environment repository.
2. In the cluster at admission, with the policy controller of Sigstore.
3. In the cluster at admission, with Kyverno.

## Decision

- Provenance: option 1. The job `provenance` of `release.yml` runs once for each image of a candidate and attests the digest of its image list, the one a chart pins, and stores the attestation at GitHub and in the registry. The repository is public, so this costs nothing and needs no other tool.
- SBOM: option 3. Trivy, which already scans the images, writes a CycloneDX and an SPDX document for each platform of an image, and each is attested to the digest of that platform.
- A binary built by `cargo build` names no crate it was made of, so the SBOM of the image of a service listed six packages of Debian and nothing else, read from the image of 0.18.0 on 2026-12-11. The owner chose on that day to build with `cargo auditable build`, which writes the crates into the binary, over an SBOM written from `Cargo.lock`, which lists what the workspace uses and not what one image holds. The image scan reads the same list, so it now finds a vulnerable crate in an image.
- Check: option 1 first, then option 2. `release_candidate.py promote` asks `gh attestation verify` for the provenance of every candidate, signed by `release.yml` of this repository, before any image gets the tag. The policy controller is an issue of its own and starts with a warning, as the admission policy of decision 0097 did.

This record holds the three decisions of the issue. The provenance and its check at a tag are the first PR, the SBOMs the second, the check in `make deploy-dev` and `make promote-prod` the third.

## What we gave up

- The attestation ties the release to GitHub: the identity that signs is the workflow of GitHub Actions, and a private repository needs a paid plan for it.
- That a workflow signed a digest is written to the public log of Sigstore. The repository and its images are public already.
- The registry stores an attestation as a tag `sha256-<digest>` next to the image, since it has no referrers API, so the list of tags of a package grows by them.
- Until the cluster checks at admission, a pod started by hand or from an environment repository edited by hand is not checked.
- The releases up to 0.18.0 have no provenance and get none.
- Two SBOM formats are two documents for each platform of each image.
- `cargo-auditable` is one more build tool, installed in the image that builds the services at a version `backend/Dockerfile` names, which Dependabot does not raise. The binary grows by about 3 kB.

## When to decide again

- The images move to a registry of their own, because an attestation is not copied with a digest.
- The repository becomes private.
- A check of the provenance at a tag fails a release for a reason that is not a missing or foreign attestation.

## Links

- [#492](https://github.com/chrysaor/jaypay-rs/issues/492)
- [0097](archive/0051-0100/0097-the-api-server-checks-every-pod-of-an-environment-against-three-rules.md)
- [Using artifact attestations](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations)
