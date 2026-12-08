# 0095. Where the SDK is published, and how its versions and the versions of the API are named

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

#201 took over the question from #29 and #31: where the SDK is published, and how its versions and the versions of the API are named. The owner asked for the options and a recommendation, and that nothing is published yet.

When the question came up, `@jaypay/checkout` was a private workspace of `frontend/` without a version. Its entries point at TypeScript sources, so only a workspace of this repository can import it. The API has no version: the checkout sessions answer at `/api/payment/checkout/sessions` of the customer site. The SDK ignores a field it does not know, which a test holds, and refuses a `status` it does not know as `INVALID_RESPONSE`.

## Options

Where the package is published:

1. The public npm registry, as `@jaypay/checkout`. A merchant installs it with no configuration. It needs the npm organisation `jaypay`, a build to JavaScript with type declarations, and a publishing step in the release workflow. A version that was published stays public.
2. GitHub Packages. The scope must be the owner of the repository, so the name changes, and a merchant needs a GitHub token to install even a public package.
3. Not published. A merchant copies the package or calls the two endpoints itself, as shop-server does.

How a version of the SDK is named:

1. Its own semantic version, starting at `0.1.0`, with a tag such as `checkout-v0.1.0`. The SDK changes less often than JayPay.
2. The version of the JayPay release. Every release publishes a package, also when the SDK did not change.

How a version of the API is named:

1. No name. The API only adds, and a change that breaks a merchant is not made.
2. A number in the path, `/v1/checkout/sessions`. A breaking change opens `/v2` and both run for a time.
3. A date in a header, such as `JayPay-Version: 2026-12-07`, pinned for each key. It allows many small breaking changes and needs code that answers every pinned version.

## Decision

The owner decided on 2026-12-08:

- The SDK is not published to npm or to another registry. It stays a private workspace of `frontend/`.
- The SDK has its own semantic version all the same, starting at `0.1.0`. A change of what a shop imports or receives raises the version in the same pull request, and the README of the package lists every version with what changed and the release of JayPay it came with. A test of the package fails when the newest row of that list is not the version of `package.json`.

How a version of the API is named is not decided. The agent that built the step recommends `/v1` in the path, introduced before the first merchant outside the repository, together with the written rule of what is not a breaking change: a new field in an answer, a new optional field in a request, a new endpoint, a new error code on a new condition. A new value of an existing field, such as a `status`, is a breaking change, because the SDK refuses a value it does not know. #290 follows that rule by adding the field `paymentStatus` and leaving `status` alone.

## What we gave up

A merchant outside the repository cannot install the package. It copies the package or calls the two endpoints itself, as shop-server does. The version names a state of the repository and no artifact, so nothing stops two states from carrying one version except the review of the pull request.

## When to decide again

Before the first merchant outside this repository integrates, and before the SDK gets a second language.

## Links

- [#201](https://github.com/chrysaor/jaypay-rs/issues/201)
- [#290](https://github.com/chrysaor/jaypay-rs/issues/290)
- [#372](https://github.com/chrysaor/jaypay-rs/issues/372)
