# 0145. The ZAP baseline scan fails on every finding it does not accept with a reason

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

Every security check read code, files or images. None sent a request to a running stack, so nobody looked for a missing header, an open path or an answer that tells too much. [#493](https://github.com/chrysaor/jaypay-rs/issues/493) asks for the OWASP ZAP baseline scan on the gateway and the sites after `make smoke` in the smoke workflow, with the image pinned by digest, a file that lists the accepted rules with their reasons, the reports kept as an artifact of the run, and a run that fails on a finding above the accepted level.

The first scan of the local stack found on all six sites the version of nginx in `Server`, no `Permissions-Policy` and no `Cross-Origin-Embedder-Policy`, `Cross-Origin-Opener-Policy` or `Cross-Origin-Resource-Policy`, each at risk Low, and three rules at risk Informational.

## Options

For the level a finding fails at:

1. Fail on a finding of risk Low or higher, and only report Informational ones.
2. Fail on every finding of any risk that the file does not accept for that site.

For the findings at risk Low:

1. Accept them in the file.
2. Set the headers in the gateway, so the scan does not report them.

## Decision

Option 2 of both.

- `make zap` runs `zap-baseline.py` of `ghcr.io/zaproxy/zaproxy` 2.17.1, pinned by digest in the `Makefile`, on the six sites that `zap-baseline.json` names, and `scripts/stack/zap_baseline.py` decides from the JSON report of each site.
- `zap-baseline.json` accepts a rule by its number for named sites up to a risk, with the reason. A finding of the rule on another site or at a higher risk fails.
- `smoke.yml` runs it after `make smoke` and uploads `build/zap` as `zap-reports`. `release.yml` calls `smoke.yml`, so a push to a release branch runs it.
- The route of each site sets `Permissions-Policy`, the three cross-origin headers and removes `Server`. The file accepts only the three Informational rules, each with what the scan matched.

## What we gave up

- A new Informational rule of a later ZAP fails the run until a person fixes it or accepts it.
- The scan sends no attack, signs in nowhere and runs no script, so the screens behind a sign-in and the API routes are not scanned. [#30](https://github.com/chrysaor/jaypay-rs/issues/30) holds an active scan.
- The scan runs on a push to `develop` and to a release branch, not on a pull request, like the smoke.
