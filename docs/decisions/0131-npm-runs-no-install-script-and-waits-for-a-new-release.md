# 0131. npm runs no install script and waits for a new release

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

`npm audit`, the dependency review and Trivy read advisories, so they find a vulnerability that is known. A package that was published from a stolen account and runs a script when it is installed has no advisory on its first days. Dependabot waits 5 days before it proposes a release, a person who runs `npm install` waited for nothing, and `npm ci` ran install scripts, in the image build too. Nothing checked the licences of the npm packages, as cargo-deny does for the crates. [#490](https://github.com/chrysaor/jaypay-rs/issues/490) names the change, and the owner approved it on 2026-12-11.

The lock file has 287 entries. One package has an install script, `fsevents`, which is optional and for macOS alone.

## Options

1. Keep install scripts and review each new package by hand.
2. Turn install scripts off in `frontend/.npmrc`, set a wait for a new release there, and fail a check when the lock file gains a package with an install script that is not listed with a reason.

## Decision

Option 2, as the issue names it.

- `frontend/.npmrc` sets `ignore-scripts=true` and `min-release-age=5`, the days Dependabot waits. Both names are from the documentation of npm 11, and the build runs npm 11. With the first, `npm run` still runs the script it is asked for and no script before or after it.
- Tried here: `npm ci` with a wait no release meets installed what the lock file names. The wait acts when npm resolves a version, which is `make lock`.
- `scripts/verify/npm_packages.py` reads the lock file and `frontend/npm-packages.json`. It fails for a package with an install script that the file does not list with a reason, for a listed package the lock file no longer has, for a licence the file does not allow, for a package that names no licence, for one that does not come from the npm registry, and when `.npmrc` loses one of the two settings.
- The licences allowed are the ones the lock file has today: Apache-2.0, BSD-2-Clause, BSD-3-Clause, BlueOak-1.0.0, CC-BY-4.0, ISC, MIT and MPL-2.0. MPL-2.0 is `lightningcss`, a tool of the build, and CC-BY-4.0 is the data of `caniuse-lite`.
- The check and `npm audit` are the step `npm` of `make verify`, and the job `npm` of `security.yml` runs it: on a push to a long-lived branch, weekly, and on a pull request that changes `frontend/` or the check. `npm audit` left the step `dependencies`, so a change of the backend no longer runs it.
- The image build copies `.npmrc` before `npm ci`.

## What we gave up

- A package that needs its install script, such as one that downloads a binary, does not work after `npm ci` until its script is run by name. None of today's packages needs it.
- A fix that was published less than 5 days ago is not resolved by `make lock`. `npm install --min-release-age=0` on the command line takes it, which is a decision of the person who runs it.
- The licence is the one the lock file names, which is what the package declares. Nothing reads the licence text.
- A pull request that changes only the backend does not run `npm audit`. The weekly run and each push to `develop` do.

## When to decide again

- When a package the sites need cannot work without its install script.
- When npm can allow the script of one package by name in `.npmrc`: the list then moves there.

## Links

- [#490](https://github.com/chrysaor/jaypay-rs/issues/490)
- [0130](0130-the-security-jobs-run-by-what-changed-behind-one-gate.md)
