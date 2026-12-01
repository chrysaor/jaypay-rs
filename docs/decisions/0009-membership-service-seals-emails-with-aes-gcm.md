# 0009. membership-service seals emails with the aes-gcm crate

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

[#49](https://github.com/chrysaor/jaypay-rs/issues/49) writes membership-service in Rust and asks that it read the emails the Java image encrypted, and that the Java image read the emails it encrypts. `AESProvider` of the Java version 0.9.0 uses AES in GCM mode with the UTF-8 bytes of the Vault value as the key, which it accepts at 16, 24 or 32 bytes, a random 12-byte nonce and a 128-bit tag, and stores the Base64 of the nonce, the ciphertext and the tag. Its tests encrypt with keys of all three lengths. No crate the workspace builds offers AES. `ring` is in `Cargo.lock` through `rustls-webpki` but is not built, and it offers AES-GCM with 128-bit and 256-bit keys only. `base64` is built already, as a dependency of sqlx.

## Options

- `ring`, which would refuse a 24-byte key that the Java image accepts.
- `aes-gcm` of RustCrypto, which takes all three key lengths.

## Decision

`backend/Cargo.toml` names `aes-gcm` 0.11.1 with its default features and `base64` 0.22.1, and membership-service uses both. It refuses a key that is not 16, 24 or 32 bytes with the message of the Java version and does not start. It reads Base64 with or without padding, as the Java decoder does. `tests/encryption.rs` checks the three key lengths and the layout, and `tests/java_schema.rs` checks that each version reads what the other encrypted with one Vault key.

## What we gave up

- The build gets `aes-gcm` and the RustCrypto crates under it: `aead`, `aes`, `cipher`, `ctr`, `ghash`, `polyval`, `universal-hash`, `inout` and `cpubits`.
- `Cargo.lock` holds a second AES implementation next to the one in `ring` that nothing builds.

## When to decide again

When the emails move to another format, or when no key of 24 bytes has to be read any more.

## Links

- Issue [#49](https://github.com/chrysaor/jaypay-rs/issues/49)
- `AESProvider` of [the Java version 0.9.0](https://github.com/chrysaor/JayPay/blob/v0.9.0/backend/services/membership-service/src/main/java/com/jaypay/membership/adapter/out/vault/AESProvider.java)
