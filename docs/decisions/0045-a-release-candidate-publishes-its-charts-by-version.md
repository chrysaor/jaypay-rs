# 0045. A release candidate publishes its charts by version

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

What Argo CD deploys read over two repositories. The environment repository held the values, and this repository held the charts, the ApplicationSet and the installs of Argo CD, Envoy Gateway and External Secrets Operator, which an environment named by `chartRevision`, a commit of this repository. The owner asked on 2026-12-05 to read the Argo CD configuration in the environment repository, and to shape the repositories the way a company does.

## Options

- Keep the charts as a directory of this repository that an environment reads at a commit.
- Publish the charts to the registry with the version of the images, and name that version in the environment repository.

## Decision

The owner confirmed on 2026-12-05 the points of the report as recommended: charts by version in the registry, the AppProjects and ApplicationSets as plain YAML in the environment repository, Argo CD installed by hand and the add-ons deployed by Argo CD, and the bootstrap command in the environment repository. The reason the owner gave is the one above: the way a company does it.

This record covers the first step of issue [#194](https://github.com/chrysaor/jaypay-rs/issues/194).

- `make push-charts TAG=<version>` publishes every chart of `deploy/charts` but `gitops` to `ghcr.io/chrysaor/jaypay-rs-charts/<chart>`, and `release.yml` runs it for each release candidate, after the image lists.
- The version of a chart is the tag of the candidate, `X.Y.Z-rc.<sha>`, the name under which an environment already runs the images.
- `make deploy-dev` writes `chartVersion` next to `chartRevision`, and `make promote-prod` copies both. `chartRevision` goes away in the last step of the issue, when nothing reads it.
- The `gitops` chart is not published. It renders the ApplicationSet, which moves to the environment repository as plain YAML.

## What we gave up

- A chart no longer changes with a commit alone. An environment gets a chart change only through a release candidate.
- Two names for one thing while the issue is open: `chartRevision`, which the ApplicationSet reads, and `chartVersion`, which nothing reads yet.
- The version names a tag of the registry, and a tag can move. The pull request body lists the digest of each chart, and nothing pins it.

## When to decide again

- When a chart has to change between two release candidates.
- When Argo CD reads a chart by digest.

## Links

- Issue [#194](https://github.com/chrysaor/jaypay-rs/issues/194)
