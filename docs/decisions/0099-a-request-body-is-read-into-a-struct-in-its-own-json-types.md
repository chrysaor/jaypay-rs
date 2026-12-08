# 0099. A request body is read into a struct, each field in its own JSON type

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

Every request body, 37 handlers in five services, was read by `backend/libs/common/src/jackson.rs`, 308 lines that read JSON the way Jackson 2 did for the Java version: a number written as text, text written as a number, `"True"` or `1` for a flag, `1e3` or `"1000"` for an amount. The module kept each field as raw text through `RawValue` of serde_json and each service turned that text into a value with rules of its own.

[#350](https://github.com/chrysaor/jaypay-rs/issues/350) gives the reasons to change it:

- The repository is a Rust project, and a module named after a Java library with the rules of that library is what the move left behind.
- A payment API that takes `"1000"` or `1e3` for an amount takes input that no caller should send.
- The module is ours to keep safe: RUSTSEC-2026-0649 is about `RawValue`, and the code scanning flags its `serde_json::from_slice`.
- The API for merchants of [#201](https://github.com/chrysaor/jaypay-rs/issues/201) is not out yet. After it is, callers may depend on the loose input.

## Options

- Rename the module and keep its rules.
- Read each body into a struct with `#[derive(Deserialize)]`, with or without `serde_with` and a validation crate.

The owner chose the structs on 2026-12-07, without a new dependency.

## Decision

- Each request body is a struct that derives `Deserialize`, read by `body::read` of `backend/libs/common/src/body.rs` from the headers and the bytes through `axum::Json`. No service calls `serde_json::from_slice` for a request.
- A field is read in its own JSON type only. Text is a JSON string. An amount, a fee, a limit and a number of seconds are `Whole`, a JSON integer from 0, so a string, a fraction, an exponent and a negative number are refused. A flag is `true` or `false`.
- The answers stay what they were: 415 for a content type that is not JSON, 400 with the same body for JSON that does not fit, and `body::read` is called where the old reader was called, so the order of 400, 403 and 404 does not change.
- A field that tells "not sent" from "sent as null", such as `staff` and `scopes`, is `Sent<T>`, which also keeps a field of the wrong type as `Wrong` without failing the whole body. A handler that answered a wrong field with an error of its own, after other checks, still does.
- A field the struct does not name is ignored. The answer does not name the field that was wrong; that belongs to the error format of the API for merchants.
- The rules of the domain, such as the range of an amount, stay in the services. No validation crate.
- `jackson.rs` is deleted. The tests that said a field takes what Jackson takes say what is refused, and the tests that compare the answers with the Java image 0.9.0 send the strict form only.

## What we gave up

- The services no longer answer every request as the Java version 0.9.0 did. A caller that sent an amount as a string, with a fraction or with an exponent, a member number as a JSON number, or `"true"` or `1` for a flag now gets 400.
- A body that names a field twice is refused with 400, where the last value won before, because a derived struct refuses a repeated field.
- A number too large for serde_json, such as `1e400`, makes the whole body unreadable, so it answers the 400 of an unreadable body and not the error of its field.
- `-0` is not an amount, because serde_json reads it as a fraction.
- A body that is a JSON array is refused before it is read, because a derived struct would read an array by position.
