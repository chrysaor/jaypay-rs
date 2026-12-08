# 0101. TLS runs on aws-lc-rs instead of ring

## Release

0.16.0 (unreleased)

## Status

accepted

## Context

`rustls` leaves the cryptography to a provider. The services built it with the `ring` provider and named it in two places: the client that reads the keys of the cluster for the service identity, and the client that sends a webhook to a merchant. `sqlx` used the same provider for the connection to PostgreSQL.

`rustls` 0.23.48 marks `rustls::crypto::ring::default_provider` as deprecated with the note "no support for post-quantum algorithms". The build treats a warning as an error, so the update of Dependabot did not compile, and no later release of `rustls` could come in.

[#402](https://github.com/chrysaor/jaypay-rs/issues/402) names three options: move to `aws-lc-rs`, keep `ring` and allow the warning at the two places, or keep `rustls` at 0.23.46. The owner chose the first after a report that measured it.

## Decision

- `rustls`, `hyper-rustls`, `tokio-rustls` and `sqlx` are built with the `aws-lc-rs` provider, and the two clients name `rustls::crypto::aws_lc_rs::default_provider`. It is the provider `rustls` uses by default, and it brings the key exchange X25519MLKEM768.
- `rustls` is 0.23.48, and Dependabot updates it again.
- `backend/Dockerfile` is unchanged. The build image compiles the C code of `aws-lc-sys` with what it already holds.
- Measured on the image of `payment-service`, one build each without a cache: 254 seconds before and 292 after, 7.87 MB before and 8.82 MB after.

## What we gave up

- A C library that AWS maintains is in every image, and each image is about 1 MB larger. A build without a cache is about 40 seconds longer.
- `ring` stays in the build. `libs/common` uses it to check the signature of a service identity token, and `rcgen` uses it for the certificates of the tests, so two cryptography libraries are in a service until that check moves.
- Keeping `ring` with the warning allowed changes nothing today, but it lasts only until `rustls` removes the provider.
- Keeping `rustls` at 0.23.46 needs no change to the code and keeps out every later fix of the TLS library.
